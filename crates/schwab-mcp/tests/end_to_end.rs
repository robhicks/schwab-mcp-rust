use schwab_mcp::config::AppConfig;
use std::collections::HashMap;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config_vars(database_url: &str, schwab_base: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    vars.insert("SCHWAB_CLIENT_ID".to_string(), "schwab-cid".to_string());
    vars.insert("SCHWAB_CLIENT_SECRET".to_string(), "schwab-secret".to_string());
    vars.insert("SCHWAB_REDIRECT_URI".to_string(), "http://127.0.0.1:0/schwab/callback".to_string());
    vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "1".repeat(64));
    vars.insert("DATABASE_URL".to_string(), database_url.to_string());
    vars.insert("SCHWAB_OAUTH_BASE_URL".to_string(), schwab_base.to_string());
    vars.insert("SCHWAB_API_BASE_URL".to_string(), schwab_base.to_string());
    vars.insert("PUBLIC_BASE_URL".to_string(), "http://127.0.0.1:8788".to_string());
    vars
}

#[tokio::test]
async fn full_stack_oauth_then_tool_call() {
    let database_url = std::env::var("DATABASE_URL").expect("set DATABASE_URL to a running Postgres instance for this test");

    let schwab_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&schwab_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "accounts": [], "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}], "offers": []
        })))
        .mount(&schwab_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {"quote": {"lastPrice": 150}}})))
        .mount(&schwab_server)
        .await;

    let config = AppConfig::from_map(&config_vars(&database_url, &schwab_server.uri())).unwrap();
    let router = schwab_mcp::build_router(&config).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let our_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let our_base = format!("http://{our_addr}");

    // Redirects must NOT be followed automatically: steps 2 and 3 below inspect the `Location`
    // header of each 302 themselves (the plan's sketch used `reqwest::Client::new()`, whose
    // default redirect policy follows up to 10 redirects — that silently followed the redirect
    // to Schwab's authorize endpoint on the mock server, which has no handler for it, leaving
    // no `Location` header on the final 404 response).
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();

    // 1. Dynamic client registration.
    let register: serde_json::Value = http
        .post(format!("{our_base}/oauth/register"))
        .json(&serde_json::json!({"redirect_uris": ["http://127.0.0.1:0/mcp-client-cb"], "client_name": "Integration Test Client"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let client_id = register["client_id"].as_str().unwrap();
    let client_secret = register["client_secret"].as_str().unwrap();

    // 2. Kick off /oauth/authorize, capture the `state` it embeds in the redirect to Schwab
    //    (we don't follow that redirect — Schwab's own login/consent page is out of scope here).
    let verifier = "integration-test-verifier-value-long-enough";
    use base64::Engine;
    use sha2::Digest;
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let authorize_resp = http
        .get(format!(
            "{our_base}/oauth/authorize?client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A0%2Fmcp-client-cb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=csrf-1"
        ))
        .send()
        .await
        .unwrap();
    let schwab_redirect = authorize_resp.headers().get("location").unwrap().to_str().unwrap().to_string();
    let encoded_state = url::Url::parse(&schwab_redirect).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();

    // 3. Simulate Schwab's redirect back to our /schwab/callback.
    let callback_resp = http
        .get(format!("{our_base}/schwab/callback?code=schwab-auth-code&state={encoded_state}"))
        .send()
        .await
        .unwrap();
    let final_redirect = callback_resp.headers().get("location").unwrap().to_str().unwrap().to_string();
    let oauth_code = url::Url::parse(&final_redirect).unwrap().query_pairs().find(|(k, _)| k == "code").unwrap().1.to_string();

    // 4. Exchange the code for an MCP bearer token.
    let token_resp: serde_json::Value = http
        .post(format!("{our_base}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &oauth_code),
            ("redirect_uri", "http://127.0.0.1:0/mcp-client-cb"),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bearer_token = token_resp["access_token"].as_str().unwrap().to_string();

    // 5. Connect an actual MCP Streamable HTTP client using that bearer token and call a tool.
    //
    // Adapted from the plan's sketch against the real rmcp 0.17.0 client API:
    //   - `StreamableHttpClientTransport::with_client` takes a
    //     `StreamableHttpClientTransportConfig`, not a bare URI string — build one via
    //     `StreamableHttpClientTransportConfig::with_uri(...)`.
    //   - The `impl StreamableHttpClient for reqwest::Client` (needed so `with_client` accepts
    //     a plain `reqwest::Client`) lives behind the `transport-streamable-http-client-reqwest`
    //     feature, not the plan's `transport-streamable-http-client` (which only provides the
    //     client-agnostic worker/session plumbing). Cargo.toml was updated accordingly.
    //   - rmcp 0.17 pins reqwest 0.13, a distinct major version from the reqwest 0.12 the rest
    //     of this crate (and this test's own OAuth dance above) uses, so Cargo instantiates two
    //     separate `reqwest::Client` types. We pull in reqwest 0.13 under a renamed dev-dependency
    //     (`reqwest-rmcp-client`) solely to build the client this transport needs.
    //   - The plan referenced `CallToolRequestParam`, an alias for `CallToolRequestParams` that
    //     is deprecated in 0.17.0 in favor of the real name, used directly here. The struct has
    //     two additional fields beyond `name`/`arguments` (`meta`, `task`) that must be set
    //     explicitly since the type has no `Default` impl.
    use reqwest_rmcp_client as reqwest13;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
    use rmcp::transport::StreamableHttpClientTransport;
    use rmcp::ServiceExt;

    let transport = StreamableHttpClientTransport::with_client(
        reqwest13::Client::builder()
            .default_headers({
                let mut headers = reqwest13::header::HeaderMap::new();
                headers.insert("Authorization", format!("Bearer {bearer_token}").parse().unwrap());
                headers
            })
            .build()
            .unwrap(),
        StreamableHttpClientTransportConfig::with_uri(format!("{our_base}/mcp")),
    );
    let client = ().serve(transport).await.unwrap();

    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "get_quotes"));

    let result = client
        .call_tool(CallToolRequestParams {
            meta: None,
            name: "get_quotes".into(),
            arguments: Some(serde_json::json!({"symbols": "AAPL"}).as_object().unwrap().clone()),
            task: None,
        })
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(false));

    client.cancel().await.unwrap();
}
