use reqwest::Client;
use serde_json::json;
use std::time::Duration;

#[derive(Clone)]
pub struct WebhookDispatcher {
    http: Client,
    app_name: String,
    public_base_url: String,
}

impl WebhookDispatcher {
    pub fn new(app_name: String, public_base_url: String) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            app_name,
            public_base_url: public_base_url.trim_end_matches('/').to_string(),
        }
    }

    /// Fires a non-blocking Discord webhook embed (only sends to official `discord.com` / `discordapp.com` webhook URLs).
    pub fn send_embed(
        &self,
        webhook_url: &str,
        title: String,
        description: String,
        color_hex: u32,
        event_slug: &str,
    ) {
        let trimmed = webhook_url.trim();
        if trimmed.is_empty()
            || (!trimmed.starts_with("https://discord.com/api/webhooks/")
                && !trimmed.starts_with("https://discordapp.com/api/webhooks/"))
        {
            return;
        }

        let url = trimmed.to_string();
        let http = self.http.clone();
        let footer = self.app_name.clone();
        let link = format!("{}/events/{}", self.public_base_url, event_slug);

        tokio::spawn(async move {
            let payload = json!({
                "username": footer,
                "embeds": [{
                    "title": title,
                    "description": description,
                    "url": link,
                    "color": color_hex,
                    "footer": { "text": footer }
                }]
            });
            if let Err(err) = http.post(&url).json(&payload).send().await {
                tracing::warn!(error = %err, "Failed to deliver Discord webhook");
            }
        });
    }
}
