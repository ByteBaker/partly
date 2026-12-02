// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Elastic-2.0

use crate::support::{PASSWORD, Result, Server, Tls, status};
use reqwest::{
    Client, Version,
    header::{COOKIE, HeaderMap},
};
use serde_json::json;

#[tokio::test]
async fn http2_split_cookies_authenticate_and_logout_in_either_order() -> Result {
    for https in [false, true] {
        let mut server = Server::new()?;
        let tls = Tls::new("127.0.0.1", false)?;
        if https {
            tls.configure(&mut server);
        }
        server.start().await?;
        let api = server.api(true)?;
        let response = api
            .request(reqwest::Method::POST, "/api/setup")
            .json(&json!({"username":"admin", "password":PASSWORD}))
            .send()
            .await?;
        let session = response.headers()["set-cookie"]
            .to_str()?
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        status(response, 200).await?;
        let mut builder = Client::builder().no_proxy().http2_prior_knowledge();
        if https {
            builder = builder
                .add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(&tls.ca)?)?);
        }
        let client = builder.build()?;
        let endpoint = format!("{}/api/environments", server.url);
        for fields in [
            vec![session.clone()],
            vec![format!("other=x; {session}")],
            vec!["other=x".into(), session.clone()],
            vec![session.clone(), "other=x".into()],
        ] {
            let mut headers = HeaderMap::new();
            for field in fields {
                headers.append(COOKIE, field.parse()?);
            }
            let response = client.get(&endpoint).headers(headers).send().await?;
            assert_eq!(response.version(), Version::HTTP_2);
            assert_eq!(status(response, 200).await?["user"]["username"], "admin");
        }
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, "other=x".parse()?);
        headers.append(COOKIE, "partly_session=invalid".parse()?);
        status(client.get(&endpoint).headers(headers).send().await?, 401).await?;

        let mut headers = HeaderMap::new();
        headers.append(COOKIE, "other=x".parse()?);
        headers.append(COOKIE, session.parse()?);
        status(
            client
                .post(format!("{}/api/logout", server.url))
                .headers(headers.clone())
                .header("X-Partly-Request", "dashboard")
                .send()
                .await?,
            204,
        )
        .await?;
        status(client.get(endpoint).headers(headers).send().await?, 401).await?;
    }
    Ok(())
}
