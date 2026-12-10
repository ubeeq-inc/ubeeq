//! Actual wakeup SDKs. Accepted queue records remain authoritative if either
//! wakeup fails; this adapter never rolls them back or invents acknowledgement.
use serde_json::Value;
use ubeeq_durable_jobs::{Error, Notifications, Result};
pub struct AwsWakeups {
    sqs: aws_sdk_sqs::Client,
    queue_url: String,
    events: Option<(aws_sdk_eventbridge::Client, String)>,
}
impl AwsWakeups {
    pub fn from_sdk(
        config: &aws_types::SdkConfig,
        queue_url: String,
        event_bus: Option<String>,
    ) -> Result<Self> {
        Self::new(
            aws_sdk_sqs::Client::new(config),
            queue_url,
            event_bus.map(|bus| (aws_sdk_eventbridge::Client::new(config), bus)),
        )
    }

    pub fn new(
        sqs: aws_sdk_sqs::Client,
        queue_url: String,
        events: Option<(aws_sdk_eventbridge::Client, String)>,
    ) -> Result<Self> {
        if queue_url.is_empty() || events.as_ref().is_some_and(|(_, bus)| bus.is_empty()) {
            return Err(Error::external(
                "Actual queue and optional event-bus resources are required.",
            ));
        }
        Ok(Self {
            sqs,
            queue_url,
            events,
        })
    }
}
impl Notifications for AwsWakeups {
    async fn available(&self, detail: Value) -> Result<()> {
        // Object insertion order in the original wire detail is part of the
        // notification protocol even though durable JSON identity is canonical.
        let detail = format!(
            "{{\"id\":{},\"type\":{},\"cellId\":{}}}",
            detail["id"], detail["type"], detail["cellId"]
        );
        self.sqs
            .send_message()
            .queue_url(&self.queue_url)
            .message_body(&detail)
            .send()
            .await
            .map_err(|error| {
                use aws_sdk_sqs::error::ProvideErrorMetadata;
                error.as_service_error().map_or_else(
                    || Error::external("Queue wakeup outcome requires reconciliation."),
                    |e| Error {
                        name: e.code().unwrap_or("Error").into(),
                        message: e.message().unwrap_or("Queue wakeup failed.").into(),
                        code: None,
                    },
                )
            })?;
        if let Some((client, bus)) = &self.events {
            let entry = aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                .event_bus_name(bus)
                .source("ubeeq.jobs")
                .detail_type("job.available")
                .detail(detail)
                .build();
            client
                .put_events()
                .entries(entry)
                .send()
                .await
                .map_err(|error| {
                    use aws_sdk_eventbridge::error::ProvideErrorMetadata;
                    error.as_service_error().map_or_else(
                        || Error::external("Queue event outcome requires reconciliation."),
                        |e| Error {
                            name: e.code().unwrap_or("Error").into(),
                            message: e.message().unwrap_or("Queue event failed.").into(),
                            code: None,
                        },
                    )
                })?;
        }
        Ok(())
    }
}
