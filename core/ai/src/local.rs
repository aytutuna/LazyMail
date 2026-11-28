use std::time::Duration;

use serde_json::Value;

use crate::http;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundServer {
    pub name: String,
    /// The OpenAI-style base address, ending in /v1.
    pub base: String,
    pub models: Vec<String>,
}

const CANDIDATES: [(&str, u16); 2] = [("Ollama", 11434), ("LM Studio", 1234)];

/// Looks for Ollama and LM Studio on their usual ports at 127.0.0.1, then ::1.
pub async fn discover() -> Vec<FoundServer> {
    let mut bases = Vec::new();
    for (name, port) in CANDIDATES {
        bases.push((name, format!("http://127.0.0.1:{port}/v1")));
        bases.push((name, format!("http://[::1]:{port}/v1")));
    }
    let bases: Vec<(&str, &str)> = bases.iter().map(|(n, b)| (*n, b.as_str())).collect();
    discover_at(&bases).await
}

/// Asks each address for its model list; the first address of a name that answers wins.
pub async fn discover_at(candidates: &[(&str, &str)]) -> Vec<FoundServer> {
    let client = http::client();
    let mut found: Vec<FoundServer> = Vec::new();
    for (name, base) in candidates {
        if found.iter().any(|f| f.name == *name) {
            continue;
        }
        let response = client
            .get(format!("{}/models", base.trim_end_matches('/')))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        let Ok(response) = response else { continue };
        if !response.status().is_success() {
            continue;
        }
        let Ok(v) = response.json::<Value>().await else {
            continue;
        };
        let Some(data) = v.get("data").and_then(Value::as_array) else {
            continue;
        };
        found.push(FoundServer {
            name: name.to_string(),
            base: base.trim_end_matches('/').to_string(),
            models: data
                .iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect(),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn server_with(models: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        let data: Vec<Value> = models.iter().map(|m| json!({"id": m})).collect();
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": data})))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn finds_servers_that_answer_and_skips_the_rest() {
        let ollama = server_with(&["qwen3:4b", "llama3.2"]).await;
        let dead_uri = crate::http::dead_address();
        let ollama_base = format!("{}/v1", ollama.uri());
        let dead_base = format!("{dead_uri}/v1");
        let found = discover_at(&[("LM Studio", &dead_base), ("Ollama", &ollama_base)]).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Ollama");
        assert_eq!(found[0].models, vec!["qwen3:4b", "llama3.2"]);
        assert_eq!(found[0].base, ollama_base);
    }

    #[tokio::test]
    async fn the_first_address_for_a_name_wins() {
        let a = server_with(&["a"]).await;
        let b = server_with(&["b"]).await;
        let (a, b) = (format!("{}/v1", a.uri()), format!("{}/v1", b.uri()));
        let found = discover_at(&[("Ollama", &a), ("Ollama", &b)]).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].models, vec!["a"]);
    }

    #[tokio::test]
    async fn an_answer_that_is_not_a_model_list_is_not_a_server() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>hello</html>"))
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        assert!(discover_at(&[("Ollama", &base)]).await.is_empty());
    }
}
