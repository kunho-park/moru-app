//! Slow mode's batch endpoint for the app's model clients: the client's own
//! route ([`moru_llm::batch`]), with provider diagnostics redacted as the
//! streaming calls' are.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use moru_llm::batch::{
    BatchClient, BatchError, BatchLimits, BatchResult, BatchStatus, Lookup, Newest,
};
use moru_llm::{AssistantMessage, Client, Request};
use moru_translate::model::BoxFuture;
use moru_translate::{Item, RemoteBatches};

use crate::models::{redact_message, redact_text};

/// The model transport's settings without its read and total timeouts: a
/// read timeout runs from sending until the answer begins, so a 32 MiB
/// upload on a slow uplink would fail long before its own deadline. Every
/// batch call has a deadline of its own ([`moru_llm::batch::Deadlines`]).
/// `None` if it cannot be built; the model transport serves then.
static TRANSPORT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .ok()
});

/// `client`'s batch endpoint, when its route has one.
pub(crate) fn batches(client: &Client, key: Option<Arc<str>>) -> Option<Arc<dyn RemoteBatches>> {
    let mut inner = BatchClient::for_client(client)?;
    if let Some(http) = TRANSPORT.as_ref() {
        inner = inner.with_http(http.clone());
    }
    Some(Arc::new(Redacted { inner, key }))
}

struct Redacted {
    inner: BatchClient,
    key: Option<Arc<str>>,
}

impl Redacted {
    fn error(&self, mut error: BatchError) -> BatchError {
        if let Some(key) = self.key.as_deref() {
            redact_text(&mut error.message, key);
        }
        error
    }

    fn turn(&self, mut message: AssistantMessage) -> AssistantMessage {
        if let Some(key) = self.key.as_deref() {
            redact_message(&mut message, key);
        }
        message
    }
}

impl RemoteBatches for Redacted {
    fn model(&self) -> String {
        RemoteBatches::model(&self.inner)
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        RemoteBatches::ceiling_usd(&self.inner, request)
    }

    fn item(&self, request: &Request) -> Result<Item, Box<AssistantMessage>> {
        self.inner
            .item(request)
            .map_err(|turn| Box::new(self.turn(*turn)))
    }

    fn limits(&self) -> BatchLimits {
        RemoteBatches::limits(&self.inner)
    }

    fn submit<'a>(
        &'a self,
        requests: &'a [Request],
        tag: &'a str,
    ) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            RemoteBatches::submit(&self.inner, requests, tag)
                .await
                .map_err(|error| self.error(error))
        })
    }

    fn newest(&self) -> BoxFuture<'_, Result<Newest, BatchError>> {
        Box::pin(async move {
            RemoteBatches::newest(&self.inner)
                .await
                .map_err(|error| self.error(error))
        })
    }

    fn find<'a>(
        &'a self,
        lookup: &'a Lookup<'a>,
    ) -> BoxFuture<'a, Result<Option<BatchStatus>, BatchError>> {
        Box::pin(async move {
            RemoteBatches::find(&self.inner, lookup)
                .await
                .map_err(|error| self.error(error))
        })
    }

    fn status<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            RemoteBatches::status(&self.inner, id)
                .await
                .map_err(|error| self.error(error))
        })
    }

    /// Kept in the job folder until used: the key never reaches the disk.
    fn results<'a>(&'a self, status: &'a BatchStatus) -> BoxFuture<'a, Result<String, BatchError>> {
        Box::pin(async move {
            let mut raw = RemoteBatches::results(&self.inner, status)
                .await
                .map_err(|error| self.error(error))?;
            if let Some(key) = self.key.as_deref() {
                redact_text(&mut raw, key);
            }
            Ok(raw)
        })
    }

    fn decode(&self, raw: &str) -> Vec<BatchResult> {
        RemoteBatches::decode(&self.inner, raw)
            .into_iter()
            .map(|result| BatchResult {
                message: self.turn(result.message),
                ..result
            })
            .collect()
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<BatchStatus, BatchError>> {
        Box::pin(async move {
            RemoteBatches::cancel(&self.inner, id)
                .await
                .map_err(|error| self.error(error))
        })
    }
}
