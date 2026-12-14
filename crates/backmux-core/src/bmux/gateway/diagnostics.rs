//! Provider responses can contain prompts or credentials. Report the
//! endpoint name, status and a numeric delay without copying the body.
use super::{HeaderMap, StatusCode};

pub(super) fn provider_error(provider: &str, status: StatusCode, headers: &HeaderMap) -> String {
    let code = status.as_u16();
    let advice = match code {
        300..=399 => "Check the provider URL. Backmux does not follow redirects.",
        400 | 422 => "Check the request format and the model's supported features.",
        401 => "Check the provider credential in the vault.",
        402 => "Check the provider account balance.",
        403 => "Check the credential's permissions for the selected model.",
        404 | 405 => "Check the provider URL, protocol and model ID.",
        408 | 504 => "The request timed out. Check the provider's availability.",
        413 => "Reduce the prompt or attached content.",
        429 => "Check the provider's rate limits and quota.",
        500..=599 => "Check the provider's availability.",
        _ => "Check the provider settings.",
    };
    let mut message = format!("{provider} returned HTTP {code}. {advice}");
    if matches!(code, 429 | 503) {
        if let Some(seconds) = headers
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse::<u32>().ok())
        {
            message += &format!(" Retry after {seconds} s.");
        }
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_failure_limits_provider_supplied_text() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "private".parse().unwrap());
        let msg = provider_error("local", StatusCode::TOO_MANY_REQUESTS, &headers);
        assert!(msg.contains("HTTP 429") && msg.contains("quota") && !msg.contains("private"));
        headers.insert("retry-after", "12".parse().unwrap());
        let msg = provider_error("local", StatusCode::SERVICE_UNAVAILABLE, &headers);
        assert!(msg.contains("Retry after 12 s."));
        let msg = provider_error("local", StatusCode::UNAUTHORIZED, &headers);
        assert!(msg.contains("vault") && !msg.contains("Retry"));
    }
}
