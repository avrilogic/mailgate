//! Runs the service.
//!
//! ```text
//! mailgate serve                                migrate the database and serve
//! mailgate migrate                              only migrate
//! mailgate create-admin --email E --name N      print the first password
//! mailgate healthcheck                          for the container, which has no curl
//! mailgate vapid-keys                           print a new key pair for Web Push
//! ```

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use mailgate_core::kernel::{Kind, Result, refusal};
use mailgate_server::config::{self, Config};
use mailgate_server::{accounts, app, db, push, webui};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const USAGE: &str = "usage:
  mailgate serve
  mailgate migrate
  mailgate create-admin --email <e-mail> --name <name>
  mailgate healthcheck
  mailgate vapid-keys

Settings come from MAILGATE_* environment variables (docu/configuration.md).";

/// The image tag; the Dockerfile sets it.
const VERSION: &str = match option_env!("VERSION") {
    Some(v) => v,
    None => "dev",
};

/// How long a connection may wait for its next request. Longer than the 60
/// seconds a proxy such as nginx keeps one open: whoever closes first must be
/// the proxy, or a request now and then meets a closed door (502).
const IDLE: Duration = Duration::from_secs(120);

#[tokio::main]
async fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        // That something exists already is no news, nor that a request of an agent begins
        // and ends.
        .unwrap_or_else(|_| {
            tracing_subscriber::EnvFilter::new("info,sqlx::postgres::notice=warn,rmcp=warn")
        });
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mailgate: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["serve"] => serve().await,
        ["migrate"] => {
            db::open(&Config::from_env()?.database_url).await?;
            println!("the database is up to date");
            Ok(())
        }
        ["create-admin", ref options @ ..] => create_admin(options).await,
        ["healthcheck"] => healthcheck().await,
        ["vapid-keys"] => {
            print!("{}", push::webpush::generate()?);
            Ok(())
        }
        _ => Err(refusal(Kind::Invalid, USAGE)),
    }
}

async fn create_admin(options: &[&str]) -> Result<()> {
    let (mut email, mut name) = ("", "");
    for option in options.chunks(2) {
        match *option {
            ["--email" | "-email", value] => email = value,
            ["--name" | "-name", value] => name = value,
            _ => return Err(refusal(Kind::Invalid, USAGE)),
        }
    }
    let pool = db::open(&Config::from_env()?.database_url).await?;
    let (a, password) = accounts(&pool).await?.create(email, name, true).await?;
    println!(
        "admin {} created; password (shown once): {password}",
        a.email
    );
    Ok(())
}

async fn serve() -> Result<()> {
    let cfg = Config::from_env()?;
    let pool = db::open(&cfg.database_url).await?;
    let web = webui::embedded();
    if web.is_none() {
        tracing::warn!("no web app built in; serving the API only");
    }
    let app = app(&cfg, VERSION, pool.clone(), web).await?;
    // A port alone means every address of the machine, IPv6 where there is one.
    let listener = match cfg.addr.strip_prefix(':') {
        Some(port) => match TcpListener::bind(format!("[::]:{port}")).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(format!("0.0.0.0:{port}")).await?,
        },
        None => TcpListener::bind(&cfg.addr).await?,
    };
    tracing::info!(addr = %cfg.addr, version = VERSION, "mailgate is listening");

    let (stop, mut stopping) = tokio::sync::watch::channel(false);
    let chores = tokio::spawn(app.chores);
    let server = connectrpc::axum::serve(listener, app.router)
        .with_header_read_timeout(IDLE)
        .with_graceful_shutdown(async move {
            stop_signal().await;
            let _ = stop.send(true);
        });
    // After the signal: long enough for a delivery that is under way, also one
    // whose caller has left.
    let patience = async {
        let _ = stopping.wait_for(|s| *s).await;
        tokio::time::sleep(Duration::from_secs(15)).await;
    };
    let all = async {
        let done = server.await;
        mailgate_server::work_done().await;
        done
    };
    tokio::select! {
        done = all => done?,
        () = patience => tracing::warn!("stopped with requests still open"),
    }
    chores.abort();
    Ok(())
}

async fn stop_signal() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("listen for SIGTERM");
        tokio::select! {
            _ = interrupt => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = interrupt.await;
}

/// Asks the local service's /readyz.
async fn healthcheck() -> Result<()> {
    let addr = config::addr(|name| std::env::var(name).ok());
    let addr = match addr.strip_prefix(':') {
        Some(port) => format!("127.0.0.1:{port}"),
        None => addr,
    };
    let ask = async {
        let mut stream = TcpStream::connect(&addr).await?;
        let request = format!("GET /readyz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        Ok(answer.split(' ').nth(1).unwrap_or_default().to_owned())
    };
    let status: Result<String> = tokio::time::timeout(Duration::from_secs(4), ask).await?;
    match status?.as_str() {
        "200" => Ok(()),
        other => Err(refusal(
            Kind::Precondition,
            format!("readyz answered {other}"),
        )),
    }
}
