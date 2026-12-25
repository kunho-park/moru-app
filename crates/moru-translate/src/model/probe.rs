//! The model of a run nobody asked for just now
//! ([`JobControl::unattended`]): one real call finds out whether the
//! provider takes calls again, and the others wait for it. Once it goes
//! through the run is like any other, also when the provider took the call
//! and only declined what it says. Refused for anything else, none of the
//! others goes out and the run pauses again.

use std::sync::Arc;

use moru_llm::{AssistantMessage, Protocol, Request, StopReason};
use tokio::sync::Mutex;

use super::{BoxFuture, TranslationModel, fallback::ModelSwitch};
use crate::job::JobControl;
use crate::translator::{CallError, classify};

/// The protocol of a turn for a call nobody sent because the first one was
/// refused: no provider ever answers with it.
const CLOSED: &str = "moru-closed";

pub struct Probe<M> {
    member: M,
    control: JobControl,
    /// Held while the first call is out; then what refused it.
    refused: Mutex<Option<AssistantMessage>>,
}

impl<M: TranslationModel> Probe<M> {
    pub fn new(member: M, control: JobControl) -> Self {
        Probe {
            member,
            control,
            refused: Mutex::new(None),
        }
    }
}

impl<M: TranslationModel> TranslationModel for Probe<M> {
    fn id(&self) -> String {
        self.member.id()
    }

    fn sees(&self) -> bool {
        self.member.sees()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move {
            if !self.control.is_trying() {
                return self.member.complete(request).await;
            }
            let mut refused = self.refused.lock().await;
            if let Some(refusal) = &*refused {
                return refusal.clone();
            }
            // Let through while this one waited.
            if !self.control.is_trying() {
                drop(refused);
                return self.member.complete(request).await;
            }
            let message = self.member.complete(request).await;
            match message.stop_reason {
                StopReason::Aborted => message,
                StopReason::Error => {
                    let refusal = match classify(&message) {
                        CallError::Output(_) => {
                            self.control.let_through();
                            return message;
                        }
                        // It says itself what the job waits for.
                        CallError::Quota(_) => message,
                        _ => AssistantMessage {
                            protocol: Protocol::Other(CLOSED.to_owned()),
                            ..message
                        },
                    };
                    refused.insert(refusal).clone()
                }
                _ => {
                    self.control.let_through();
                    message
                }
            }
        })
    }

    fn take_switches(&self) -> Vec<ModelSwitch> {
        self.member.take_switches()
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        self.member.ceiling_usd(request)
    }

    fn metered(&self) -> bool {
        self.member.metered()
    }

    fn batches(&self) -> Option<Arc<dyn crate::slow::RemoteBatches>> {
        self.member.batches()
    }
}

/// Whether `message` stands for the refusal that ended a try.
pub fn is_closed(message: &AssistantMessage) -> bool {
    message.stop_reason == StopReason::Error
        && matches!(&message.protocol, Protocol::Other(name) if name == CLOSED)
}
