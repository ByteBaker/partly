// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Elastic-2.0

use super::*;

#[test]
fn joined_and_split_cookie_fields_find_the_same_session() {
    for cookies in [
        vec!["partly_session=token"],
        vec!["other=value; partly_session=token; last=value"],
        vec!["other=value", "partly_session=token", "last=value"],
        vec!["partly_session=token", "other=value"],
    ] {
        let mut headers = HeaderMap::new();
        for cookie in cookies {
            headers.append(header::COOKIE, cookie.parse().unwrap());
        }
        assert_eq!(session(&headers), "token");
    }
}

#[test]
fn unrelated_cookie_names_never_supply_a_session() {
    let mut headers = HeaderMap::new();
    assert!(session(&headers).is_empty());
    for cookie in [
        "other=value",
        "not_partly_session=token",
        "partly_session_extra=token",
    ] {
        headers.append(header::COOKIE, cookie.parse().unwrap());
    }
    assert!(session(&headers).is_empty());
}
