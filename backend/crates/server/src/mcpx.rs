//! What the tools of every module share: how a tool is made and served by the
//! Model Context Protocol, who calls it, and how errors reach the agent.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any};
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt, Full};
use mailgate_core::kernel::{Actor, Error, Kind, Result, refusal};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool as About, ToolAnnotations,
};
use rmcp::schemars::JsonSchema;
use rmcp::schemars::generate::SchemaSettings;
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::linger::linger;
use crate::recheck;

/// Clients without a shell send files in base64, up to 15 MB each.
const MAX_REQUEST: usize = 24 << 20;
const VERSION: &str = "mcp-protocol-version";
const JSON: &str = "application/json";
const EVENTS: &str = "text/event-stream";

/// Says whether a call that was let through may go on.
pub type Still = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

/// Who calls, as the bearer check found out, and whether they still may. The
/// check puts it into the extensions of the HTTP request.
#[derive(Clone)]
pub struct Caller {
    pub actor: Actor,
    pub still: Still,
}

type Run = dyn Fn(Actor, JsonObject) -> BoxFuture<'static, Result<CallToolResult>> + Send + Sync;

/// A tool of a module: what agents read of it, and what it does.
pub struct Tool {
    about: About,
    run: Box<Run>,
}

impl Tool {
    /// Tells agents what to expect of the tool.
    pub fn hints(mut self, hints: ToolAnnotations) -> Tool {
        self.about.annotations = Some(hints);
        self
    }
}

/// The hints of a tool that only reads.
pub fn reads() -> ToolAnnotations {
    ToolAnnotations::new().read_only(true).idempotent(false)
}

/// The hints of a tool that changes something and destroys nothing.
pub fn adds() -> ToolAnnotations {
    reads().read_only(false).destructive(false)
}

/// Makes a tool of a service that answers with the fields of `Out`.
pub fn tool<S, In, Out, F>(
    service: &S,
    name: &'static str,
    description: impl Into<Cow<'static, str>>,
    run: impl Fn(S, Actor, In) -> F + Send + Sync + 'static,
) -> Tool
where
    S: Clone + Send + Sync + 'static,
    In: DeserializeOwned + JsonSchema + 'static,
    Out: Serialize + JsonSchema + 'static,
    F: Future<Output = Result<Out>> + Send + 'static,
{
    let settings = SchemaSettings::draft2020_12().for_serialize();
    let about = About::new(name, description, takes::<In>())
        .with_raw_output_schema(schema::<Out>(settings));
    make(service.clone(), about, run, |out| {
        Ok(CallToolResult::structured(serde_json::to_value(out)?))
    })
}

/// Makes a tool that answers with content: text, pictures, files.
pub fn content_tool<S, In, F>(
    service: &S,
    name: &'static str,
    description: impl Into<Cow<'static, str>>,
    run: impl Fn(S, Actor, In) -> F + Send + Sync + 'static,
) -> Tool
where
    S: Clone + Send + Sync + 'static,
    In: DeserializeOwned + JsonSchema + 'static,
    F: Future<Output = Result<Vec<ContentBlock>>> + Send + 'static,
{
    let about = About::new(name, description, takes::<In>());
    make(service.clone(), about, run, |content| {
        Ok(CallToolResult::success(content))
    })
}

fn make<S, In, Out, F>(
    service: S,
    about: About,
    run: impl Fn(S, Actor, In) -> F + Send + Sync + 'static,
    result: fn(Out) -> Result<CallToolResult>,
) -> Tool
where
    S: Clone + Send + Sync + 'static,
    In: DeserializeOwned,
    Out: 'static,
    F: Future<Output = Result<Out>> + Send + 'static,
{
    let takes = Value::Object((*about.input_schema).clone());
    let run = move |actor, arguments| {
        let mut input = Value::Object(arguments);
        let input = check(&takes, &mut input, "")
            .and_then(|()| serde_json::from_value(input).map_err(|e| e.to_string()))
            .map_err(|e| refusal(Kind::Invalid, format!("validating \"arguments\": {e}")));
        let work = input.map(|input| run(service.clone(), actor, input));
        let work = async move {
            let mut result = result(work?.await?)?;
            result.is_error = None; // it is not worth saying
            Ok(result)
        };
        Box::pin(work) as BoxFuture<_>
    };
    Tool {
        about,
        run: Box::new(run),
    }
}

fn takes<In: JsonSchema>() -> Arc<JsonObject> {
    schema::<In>(SchemaSettings::draft2020_12())
}

fn schema<T: JsonSchema>(mut settings: SchemaSettings) -> Arc<JsonObject> {
    settings.inline_subschemas = true;
    let mut schema = settings.into_generator().into_root_schema_for::<T>().into();
    plain(&mut schema);
    match schema {
        Value::Object(schema) => Arc::new(schema),
        _ => unreachable!("a tool takes and answers a struct"),
    }
}

/// Leaves of a schema what an agent needs. An object takes no unknown field,
/// and a list that is left out may be null too.
fn plain(schema: &mut Value) {
    let Some(map) = schema.as_object_mut() else {
        return;
    };
    for key in ["$schema", "title", "default"] {
        map.remove(key);
    }
    if map.remove("format").is_some_and(|f| f == "uint32") {
        map.insert("maximum".into(), json!(u32::MAX));
    }
    if let Some(items) = map.get_mut("items") {
        plain(items);
        map.insert("type".into(), json!(["null", "array"]));
    } else if (map.get("type")).is_some_and(|t| t.to_string().contains("object")) {
        map.insert("additionalProperties".into(), json!(false));
    }
    if let Some(Value::Object(properties)) = map.get_mut("properties") {
        properties.values_mut().for_each(plain);
    }
}

/// Holds `value` against a schema that `plain` made, and says what is wrong so
/// that an agent can do better. 3.0 is the whole number 3, and a field that is
/// null is left out.
fn check(schema: &Value, value: &mut Value, path: &str) -> std::result::Result<(), String> {
    let at = if path.is_empty() { "root" } else { path };
    fits(schema, value, path).map_err(|e| format!("validating {at}: {e}"))
}

fn fits(schema: &Value, value: &mut Value, path: &str) -> std::result::Result<(), String> {
    let number = value.as_f64();
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) if number.is_some_and(|n| n.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    let want: Vec<_> = match &schema["type"] {
        Value::Array(types) => types.iter().filter_map(Value::as_str).collect(),
        one => one.as_str().into_iter().collect(),
    };
    if !want.contains(&kind) {
        let value = value.as_str().map_or(value.to_string(), str::to_owned);
        let one_of = if want.len() > 1 { "one of " } else { "" };
        let want = want.join(", ");
        return Err(format!(
            "type: {value} has type {kind:?}, want {one_of}{want:?}"
        ));
    }
    if let Some(n) = number {
        if let Some(min) = schema["minimum"].as_f64().filter(|min| n < *min) {
            return Err(format!("minimum: {value} is less than {min}"));
        }
        if let Some(max) = schema["maximum"].as_f64().filter(|max| n > *max) {
            return Err(format!("maximum: {value} is greater than {max}"));
        }
        if value.is_f64() && n.abs() < i64::MAX as f64 {
            *value = json!(n as i64);
        }
    }
    match value {
        Value::Array(list) => {
            for item in list {
                check(&schema["items"], item, &format!("{path}/items"))?;
            }
        }
        Value::Object(fields) => {
            let none = JsonObject::new();
            let known = schema["properties"].as_object().unwrap_or(&none);
            for (name, schema) in known {
                if let Some(field) = fields.get_mut(name) {
                    check(schema, field, &format!("{path}/properties/{name}"))?;
                }
            }
            let more: Vec<_> = fields.keys().filter(|k| !known.contains_key(*k)).collect();
            if !more.is_empty() {
                return Err(format!("unexpected additional properties {more:?}"));
            }
            fields.retain(|_, v| !v.is_null());
            let required = schema["required"].as_array().into_iter().flatten();
            let missing: Vec<_> = required
                .filter_map(Value::as_str)
                .filter(|name| !fields.contains_key(*name))
                .collect();
            if !missing.is_empty() {
                return Err(format!("required: missing properties: {missing:?}"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The agent reads a refusal as it is, for it says what to do; a fault is
/// logged.
fn refused(tool: &str, e: Error) -> CallToolResult {
    let words = match e {
        Error::Refusal { msg, .. } => msg,
        Error::Fault(e) => {
            tracing::error!(tool, error = %e, "tool failed");
            "internal error; try again later".into()
        }
    };
    CallToolResult::error(vec![ContentBlock::text(words)])
}

#[derive(Clone)]
struct Tools {
    all: Arc<BTreeMap<Cow<'static, str>, Tool>>,
    version: Arc<str>,
    instructions: Arc<str>,
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        let mut can = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .build();
        can.logging = Some(JsonObject::new());
        ServerConfig::new(can)
            .with_server_info(Implementation::new("mailgate", self.version.as_ref()))
            .with_instructions(self.instructions.as_ref())
    }

    /// No call says anything in between, so there is nothing to set.
    #[expect(deprecated)]
    async fn set_level(
        &self,
        _: rmcp::model::SetLevelRequestParams,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<(), ErrorData> {
        Ok(())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        let all = self.all.values().map(|t| t.about.clone()).collect();
        Ok(ListToolsResult::with_all_items(all))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let name = request.name;
        let Some(tool) = self.all.get(&name) else {
            let words = format!("unknown tool {name:?}");
            return Err(ErrorData::invalid_params(words, None));
        };
        let http = context.extensions.get::<Parts>();
        let Some(caller) = http.and_then(|parts| parts.extensions.get::<Caller>()) else {
            let e = refusal(Kind::Unauthenticated, "no valid access token");
            return Ok(refused(&name, e).into());
        };
        let work = (tool.run)(caller.actor.clone(), request.arguments.unwrap_or_default());
        // What is cut answers for the call, not for the tool.
        let done = recheck::run(|| (caller.still)(), work).await;
        let done = done.map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(done.unwrap_or_else(|e| refused(&name, e)).into())
    }
}

type Service = StreamableHttpService<Tools, NeverSessionManager>;

type Build<K> = dyn Fn(&K) -> Vec<Tool> + Send + Sync;

/// The MCP server. The descriptions of its tools name settings `K`, such as
/// limits, so it is built again when an admin changed them.
pub struct Toolbox<K> {
    settings: Box<dyn Fn() -> BoxFuture<'static, Result<K>> + Send + Sync>,
    version: Arc<str>,
    instructions: Arc<str>,
    build: Box<Build<K>>,
    built: Mutex<Option<(K, Service)>>,
}

impl<K: Clone + Default + PartialEq + Send + Sync + 'static> Toolbox<K> {
    /// `settings` is asked at each request. An agent reads `instructions`
    /// before anything else.
    pub fn new<F: Future<Output = Result<K>> + Send + 'static>(
        settings: impl Fn() -> F + Send + Sync + 'static,
        version: &str,
        instructions: &str,
        build: impl Fn(&K) -> Vec<Tool> + Send + Sync + 'static,
    ) -> Toolbox<K> {
        Toolbox {
            settings: Box::new(move || Box::pin(settings())),
            version: version.into(),
            instructions: instructions.into(),
            build: Box::new(build),
            built: Mutex::default(),
        }
    }

    /// Answers on the path it is mounted at. The bearer check goes around it.
    pub fn route<S: Clone + Send + Sync + 'static>(self) -> MethodRouter<S> {
        let tools = Arc::new(self);
        any(move |request: Request| {
            let tools = tools.clone();
            async move { tools.answer(request).await }
        })
    }

    async fn answer(&self, request: Request) -> Response {
        let (mut head, mut body) = request.into_parts();
        let mut sent = Vec::new();
        while let Some(frame) = body.frame().await {
            let Ok(frame) = frame else {
                return (StatusCode::BAD_REQUEST, "failed to read body").into_response();
            };
            let Ok(data) = frame.into_data() else {
                continue;
            };
            if sent.len() + data.len() > MAX_REQUEST {
                let words = format!("request body exceeds {MAX_REQUEST} bytes");
                let answer = (StatusCode::PAYLOAD_TOO_LARGE, words).into_response();
                return linger(answer, body);
            }
            sent.extend_from_slice(&data);
        }
        lenient(&mut head.headers, &sent);
        let request = Request::from_parts(head, Full::new(Bytes::from(sent)));
        let mut answer = self.service().await.handle(request).await.map(Body::new);
        let cache = HeaderValue::from_static("no-cache, no-transform");
        answer.headers_mut().insert(header::CACHE_CONTROL, cache);
        answer
    }

    async fn service(&self) -> Service {
        let now = (self.settings)().await;
        let mut built = self.built.lock().unwrap_or_else(|e| e.into_inner());
        let now = now.unwrap_or_else(|e| {
            tracing::error!(error = %e, "reading the settings for the tool descriptions failed");
            let last = built.as_ref().map(|(last, _)| last.clone());
            last.unwrap_or_default()
        });
        match &*built {
            Some((last, service)) if *last == now => service.clone(),
            _ => {
                let service = self.serve((self.build)(&now));
                *built = Some((now, service.clone()));
                service
            }
        }
    }

    /// No request knows of another: there are no sessions, and each answer is
    /// one JSON.
    fn serve(&self, tools: Vec<Tool>) -> Service {
        let all = tools.into_iter().map(|t| (t.about.name.clone(), t));
        let tools = Tools {
            all: Arc::new(all.collect()),
            version: self.version.clone(),
            instructions: self.instructions.clone(),
        };
        // It would refuse every name but localhost. What it protects from is a
        // page that uses what the browser sends by itself, and that is no token.
        let mut how = StreamableHttpServerConfig::default().disable_allowed_hosts();
        how.legacy_session_mode = false;
        how.json_response = true;
        how.max_request_body_bytes = MAX_REQUEST;
        StreamableHttpService::new(move || Ok(tools.clone()), Arc::default(), how)
    }
}

/// Lets through what the library is stricter about than the clients out there:
/// `Accept: */*`, and a first call that names one version in the header and
/// wishes another.
fn lenient(headers: &mut HeaderMap, sent: &[u8]) {
    #[derive(Deserialize)]
    struct Call<'a> {
        #[serde(borrow)]
        method: Cow<'a, str>,
    }
    if headers.contains_key(VERSION)
        && serde_json::from_slice::<Call>(sent).is_ok_and(|call| call.method == "initialize")
    {
        headers.remove(VERSION);
    }
    let accepts = headers.get_all(header::ACCEPT).iter();
    let accepts: Vec<_> = accepts
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.split(';').next().unwrap_or_default().trim())
        .collect();
    let any = |of: [&str; 3]| accepts.iter().any(|a| of.contains(a));
    if any([JSON, "application/*", "*/*"]) && any([EVENTS, "text/*", "*/*"]) {
        let both = HeaderValue::from_static("application/json, text/event-stream");
        headers.insert(header::ACCEPT, both);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::time::Duration;

    use axum::Router;
    use mailgate_core::kernel::fault;
    use rmcp::schemars;
    use tower::ServiceExt;

    use super::*;

    #[derive(Deserialize, JsonSchema)]
    struct Words {
        /// what to say
        say: String,
        #[serde(default)]
        times: u32,
        #[serde(default)]
        to: Vec<String>,
        #[serde(default)]
        again: Option<Again>,
    }

    #[derive(Deserialize, JsonSchema)]
    struct Again {
        times: u32,
    }

    #[derive(Serialize, JsonSchema)]
    struct Said {
        said: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        to: String,
    }

    async fn say(_: (), _: Actor, w: Words) -> Result<Said> {
        match w.say.as_str() {
            "fault" => Err(fault("the password of the database")),
            "refusal" => Err(refusal(Kind::NotFound, "there is no such word")),
            "long" => std::future::pending().await,
            _ => Ok(Said {
                said: w
                    .say
                    .repeat(w.again.map_or(w.times, |again| again.times) as usize),
                to: w.to.join(","),
            }),
        }
    }

    fn served(limit: impl Fn() -> Result<i64> + Send + Sync + 'static) -> Router {
        let toolbox = Toolbox::new(
            move || std::future::ready(limit()),
            "1.2.3",
            "hello",
            |limit: &i64| vec![tool(&(), "say", format!("at most {limit}"), say).hints(adds())],
        );
        Router::new().route("/mcp", toolbox.route())
    }

    fn caller(still: impl Fn() -> Result<()> + Send + Sync + 'static) -> Caller {
        Caller {
            actor: Actor::default(),
            still: Arc::new(move || Box::pin(std::future::ready(still()))),
        }
    }

    async fn post(app: &Router, caller: Option<Caller>, body: Value) -> (StatusCode, Value) {
        let mut request = Request::post("/mcp")
            .header(header::HOST, "mail.example.org")
            .header(header::CONTENT_TYPE, JSON)
            .header(header::ACCEPT, "*/*")
            .header(VERSION, "2025-06-18")
            .body(Body::from(body.to_string()))
            .unwrap();
        if let Some(caller) = caller {
            request.extensions_mut().insert(caller);
        }
        let answer = app.clone().oneshot(request).await.unwrap();
        let status = answer.status();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn call(app: &Router, name: &str, arguments: Value) -> Value {
        let params = json!({"name": name, "arguments": arguments});
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        post(app, Some(caller(|| Ok(()))), call).await.1
    }

    /// The words are those of the library before; agents have learned from them.
    #[tokio::test]
    async fn arguments_are_held_against_the_schema() {
        let app = served(|| Ok(1));
        let root = "validating \"arguments\": validating root: ";
        for (arguments, words) in [
            (json!({}), "required: missing properties: [\"say\"]"),
            (
                json!({"say": null}),
                "validating /properties/say: type: null has type \"null\", want \"string\"",
            ),
            (
                json!({"say": 1}),
                "validating /properties/say: type: 1 has type \"integer\", want \"string\"",
            ),
            (
                json!({"say": 1.5}),
                "validating /properties/say: type: 1.5 has type \"number\", want \"string\"",
            ),
            (
                json!({"say": "a", "more": 1, "other": 2}),
                "unexpected additional properties [\"more\", \"other\"]",
            ),
            (
                json!({"say": "a", "to": "b"}),
                "validating /properties/to: type: b has type \"string\", want one of \"null, array\"",
            ),
            (
                json!({"say": "a", "to": ["b", 1]}),
                "validating /properties/to: validating /properties/to/items: type: 1 has type \"integer\", want \"string\"",
            ),
            (
                json!({"say": "a", "times": -1}),
                "validating /properties/times: minimum: -1 is less than 0",
            ),
            (
                json!({"say": "a", "times": 4294967296i64}),
                "validating /properties/times: maximum: 4294967296 is greater than 4294967295",
            ),
            (
                json!({"say": "a", "again": {}}),
                "validating /properties/again: required: missing properties: [\"times\"]",
            ),
            (
                json!({"say": "a", "again": {"times": 1, "m": 1}}),
                "validating /properties/again: unexpected additional properties [\"m\"]",
            ),
        ] {
            let want = json!({"isError": true, "content": [{"type": "text", "text": format!("{root}{words}")}]});
            assert_eq!(
                call(&app, "say", arguments.clone()).await["result"],
                want,
                "{arguments}"
            );
        }
        // Whole numbers with a point, and null for what may be left out.
        let arguments = json!({"say": "a", "times": 2.0, "to": null, "again": null});
        let said = call(&app, "say", arguments).await;
        assert_eq!(
            said["result"],
            json!({"content": [{"type": "text", "text": "{\"said\":\"aa\"}"}], "structuredContent": {"said": "aa"}})
        );
    }

    #[tokio::test]
    async fn errors() {
        let app = served(|| Ok(1));
        for (say, words) in [
            ("refusal", "there is no such word"),
            ("fault", "internal error; try again later"),
        ] {
            let result = &call(&app, "say", json!({"say": say})).await["result"];
            assert_eq!(
                (&result["isError"], &result["content"][0]["text"]),
                (&json!(true), &json!(words))
            );
        }
        let unknown = call(&app, "nope", json!({})).await;
        assert_eq!(
            unknown["error"],
            json!({"code": -32602, "message": "unknown tool \"nope\""})
        );
        let params = json!({"name": "say", "arguments": {"say": "a"}});
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let (_, nobody) = post(&app, None, message).await;
        assert_eq!(
            nobody["result"]["content"][0]["text"],
            "no valid access token"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_is_cut_when_the_right_has_ended() {
        let active = Arc::new(AtomicBool::new(true));
        let still = {
            let active = active.clone();
            caller(move || match active.load(Ordering::SeqCst) {
                true => Ok(()),
                false => Err(refusal(Kind::Unauthenticated, "the token is invalid")),
            })
        };
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            active.store(false, Ordering::SeqCst);
        });
        let params = json!({"name": "say", "arguments": {"say": "long"}});
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let (_, cut) = post(&served(|| Ok(1)), Some(still), message).await;
        assert_eq!(
            cut["error"],
            json!({"code": -32603, "message": "the token is invalid"})
        );
    }

    #[tokio::test]
    async fn the_descriptions_follow_the_settings() {
        static LIMIT: AtomicI64 = AtomicI64::new(-1);
        let app = served(|| match LIMIT.load(Ordering::SeqCst) {
            -1 => Err(fault("the database is away")),
            limit => Ok(limit),
        });
        for (limit, words) in [
            (-1, "at most 0"),
            (5, "at most 5"),
            (7, "at most 7"),
            (-1, "at most 7"),
        ] {
            LIMIT.store(limit, Ordering::SeqCst);
            let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
            let (_, list) = post(&app, None, list).await;
            assert_eq!(list["result"]["tools"][0]["description"], words);
        }
    }

    #[tokio::test]
    async fn a_request_that_is_too_large() {
        let long = json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": {"x": "x".repeat(MAX_REQUEST)}});
        let (status, _) = post(&served(|| Ok(1)), None, long).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }
}
