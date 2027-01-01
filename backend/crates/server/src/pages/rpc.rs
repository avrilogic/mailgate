//! Serves PageService.

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::pages::Service;

use crate::rpcx::to_connect;

#[derive(Clone)]
pub struct Handler(pub Service);

impl pb::PageService for Handler {
    async fn list_pages(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, pb::ListPagesRequest>,
    ) -> ServiceResult<pb::ListPagesResponse> {
        let list = self.0.list().await.map_err(to_connect)?;
        let links = list.into_iter().map(|p| pb::PageLink {
            slug: p.slug,
            title: p.title,
            ..Default::default()
        });
        Response::ok(pb::ListPagesResponse {
            pages: links.collect(),
            ..Default::default()
        })
    }

    async fn get_page(
        &self,
        _: RequestContext,
        r: ServiceRequest<'_, pb::GetPageRequest>,
    ) -> ServiceResult<pb::GetPageResponse> {
        let page = self.0.get(r.slug).await.map_err(to_connect)?;
        Response::ok(pb::GetPageResponse {
            title: page.title,
            html: page.html,
            ..Default::default()
        })
    }
}
