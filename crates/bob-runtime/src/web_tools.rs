//! Built-in read-only `web_search` and `get_weather` tools for Bob Native Harness.
//!
//! - `get_weather`: Zero-key Open-Meteo Geocoding + 1..7 day forecast with WMO condition labels.
//! - `web_search`: Prefers Tavily API key stored in Bob's own encrypted vault (`FileVaultSecretStore`,
//!   never reading `.env`), and falls back cleanly to zero-key DuckDuckGo HTML Lite + Wikipedia
//!   OpenSearch so web search works out of the box without paid keys.

use crate::{provider_slot, FileVaultSecretStore, SecretStore};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

fn http_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("Mozilla/5.0 (compatible; BobAgent/1.0; +https://bob-online.bobbik.org)")
        .build()
        .map_err(|e| format!("HTTP_CLIENT_ERROR: {e}"))
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

fn wmo_condition(code: u64) -> (&'static str, &'static str) {
    match code {
        0 => ("晴", "Clear sky"),
        1 => ("大部晴朗", "Mainly clear"),
        2 => ("多云", "Partly cloudy"),
        3 => ("阴", "Overcast"),
        45 | 48 => ("雾", "Fog"),
        51 | 53 | 55 => ("毛毛雨", "Drizzle"),
        56 | 57 => ("冻毛毛雨", "Freezing drizzle"),
        61 => ("小雨", "Slight rain"),
        63 => ("中雨", "Moderate rain"),
        65 => ("大雨", "Heavy rain"),
        66 | 67 => ("冻雨", "Freezing rain"),
        71 => ("小雪", "Slight snow"),
        73 => ("中雪", "Moderate snow"),
        75 => ("大雪", "Heavy snow"),
        77 => ("霰/雪粒", "Snow grains"),
        80..=82 => ("阵雨", "Rain showers"),
        85 | 86 => ("阵雪", "Snow showers"),
        95 => ("雷暴", "Thunderstorm"),
        96 | 99 => ("雷暴伴冰雹", "Thunderstorm with hail"),
        _ => ("多变", "Unknown"),
    }
}

pub fn get_weather(city: &str, days: usize) -> Result<Value, String> {
    let city = city.trim();
    if city.is_empty() {
        return Err("CITY_REQUIRED".to_string());
    }
    let forecast_days = days.clamp(1, 7);
    let client = http_client(12)?;

    let geo_url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count=3&language=zh&format=json",
        percent_encode(city)
    );
    let geo_json: Value = client
        .get(&geo_url)
        .send()
        .map_err(|e| format!("WEATHER_GEO_ERROR: {e}"))?
        .json()
        .map_err(|e| format!("WEATHER_GEO_PARSE_ERROR: {e}"))?;

    let loc = geo_json
        .get("results")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| format!("WEATHER_CITY_NOT_FOUND: {city}"))?;

    let lat = loc.get("latitude").and_then(Value::as_f64).unwrap_or(0.0);
    let lon = loc.get("longitude").and_then(Value::as_f64).unwrap_or(0.0);
    let name = loc.get("name").and_then(Value::as_str).unwrap_or(city);
    let admin1 = loc.get("admin1").and_then(Value::as_str).unwrap_or("");
    let country = loc.get("country").and_then(Value::as_str).unwrap_or("");

    let forecast_url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max\
         &forecast_days={forecast_days}&timezone=auto"
    );
    let w_json: Value = client
        .get(&forecast_url)
        .send()
        .map_err(|e| format!("WEATHER_FORECAST_ERROR: {e}"))?
        .json()
        .map_err(|e| format!("WEATHER_FORECAST_PARSE_ERROR: {e}"))?;

    let cur = w_json.get("current").cloned().unwrap_or_else(|| json!({}));
    let cur_code = cur.get("weather_code").and_then(Value::as_u64).unwrap_or(0);
    let (cur_zh, cur_en) = wmo_condition(cur_code);

    let daily = w_json.get("daily").cloned().unwrap_or_else(|| json!({}));
    let dates = daily.get("time").and_then(Value::as_array);
    let highs = daily.get("temperature_2m_max").and_then(Value::as_array);
    let lows = daily.get("temperature_2m_min").and_then(Value::as_array);
    let codes = daily.get("weather_code").and_then(Value::as_array);
    let probs = daily
        .get("precipitation_probability_max")
        .and_then(Value::as_array);

    let mut daily_list = Vec::new();
    if let Some(dates_arr) = dates {
        for (i, d) in dates_arr.iter().enumerate() {
            let code = codes.and_then(|a| a.get(i)).and_then(Value::as_u64).unwrap_or(0);
            let (zh, en) = wmo_condition(code);
            daily_list.push(json!({
                "date": d.as_str().unwrap_or(""),
                "condition_zh": zh,
                "condition_en": en,
                "temp_max_c": highs.and_then(|a| a.get(i)).and_then(Value::as_f64),
                "temp_min_c": lows.and_then(|a| a.get(i)).and_then(Value::as_f64),
                "rain_prob_pct": probs.and_then(|a| a.get(i)).and_then(Value::as_u64),
            }));
        }
    }

    Ok(json!({
        "location": {
            "name": name,
            "admin1": admin1,
            "country": country,
            "latitude": lat,
            "longitude": lon,
            "timezone": w_json.get("timezone").and_then(Value::as_str).unwrap_or("auto"),
        },
        "current": {
            "temperature_c": cur.get("temperature_2m").and_then(Value::as_f64),
            "apparent_temperature_c": cur.get("apparent_temperature").and_then(Value::as_f64),
            "humidity_pct": cur.get("relative_humidity_2m").and_then(Value::as_u64),
            "wind_speed_kmh": cur.get("wind_speed_10m").and_then(Value::as_f64),
            "condition_zh": cur_zh,
            "condition_en": cur_en,
        },
        "daily": daily_list,
        "source": "open-meteo",
    }))
}

fn resolve_vault_tavily_key(data_dir: Option<&Path>) -> Option<String> {
    let dir = data_dir?;
    let vault = FileVaultSecretStore::open(dir).ok()?;
    for name in ["tavily", "TAVILY_API_KEY"] {
        if let Ok(key) = vault.get(&provider_slot(name)) {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn search_tavily(query: &str, max_results: usize, api_key: &str) -> Result<Value, String> {
    let client = http_client(15)?;
    let resp = client
        .post("https://api.tavily.com/search")
        .json(&json!({
            "api_key": api_key,
            "query": query,
            "max_results": max_results,
            "include_answer": true,
            "search_depth": "basic"
        }))
        .send()
        .map_err(|e| format!("TAVILY_HTTP_ERROR: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("TAVILY_HTTP_{}", resp.status().as_u16()));
    }
    let body: Value = resp
        .json()
        .map_err(|e| format!("TAVILY_PARSE_ERROR: {e}"))?;
    let results: Vec<Value> = body
        .get("results")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(max_results)
                .map(|r| {
                    json!({
                        "title": r.get("title").and_then(Value::as_str).unwrap_or(""),
                        "url": r.get("url").and_then(Value::as_str).unwrap_or(""),
                        "snippet": r.get("content").and_then(Value::as_str).unwrap_or(""),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "engine": "tavily",
        "query": query,
        "answer": body.get("answer").and_then(Value::as_str).unwrap_or(""),
        "results": results,
    }))
}

fn html_decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    html_decode_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_ddg_href(raw_href: &str) -> String {
    let decoded_ent = html_decode_entities(raw_href);
    if let Some(pos) = decoded_ent.find("uddg=") {
        let rest = &decoded_ent[pos + 5..];
        let encoded = rest.split('&').next().unwrap_or(rest);
        if let Some(url) = percent_decode_utf8(encoded) {
            return url;
        }
    }
    if decoded_ent.starts_with("//") {
        format!("https:{decoded_ent}")
    } else {
        decoded_ent
    }
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let val = u8::from_str_radix(hex, 16).ok()?;
            out.push(val);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn parse_ddg_html_results(html: &str, max_results: usize) -> Vec<Value> {
    let mut results = Vec::new();
    let mut cursor = 0usize;
    let marker = "class=\"result__a\"";

    while results.len() < max_results {
        let Some(rel) = html[cursor..].find(marker) else {
            break;
        };
        let pos = cursor + rel;
        let tag_start = html[..pos].rfind('<').unwrap_or(pos);
        let Some(tag_end_rel) = html[pos..].find('>') else {
            break;
        };
        let tag_end = pos + tag_end_rel;
        let open_tag = &html[tag_start..tag_end];
        let href = open_tag
            .find("href=\"")
            .and_then(|h| {
                let s = &open_tag[h + 6..];
                s.find('"').map(|e| &s[..e])
            })
            .map(decode_ddg_href)
            .unwrap_or_default();

        let Some(close_a_rel) = html[tag_end + 1..].find("</a>") else {
            break;
        };
        let title_raw = &html[tag_end + 1..tag_end + 1 + close_a_rel];
        let title = strip_html_tags(title_raw);

        let next_chunk_end = (tag_end + 1 + close_a_rel + 1200).min(html.len());
        let snippet_chunk = &html[tag_end + 1 + close_a_rel..next_chunk_end];
        let snippet = snippet_chunk
            .find("result__snippet")
            .and_then(|s_idx| {
                let after = &snippet_chunk[s_idx..];
                let gt = after.find('>')?;
                let body = &after[gt + 1..];
                let end = body.find("</a>").or_else(|| body.find("</div>"))?;
                Some(strip_html_tags(&body[..end]))
            })
            .unwrap_or_default();

        if !title.is_empty() && !href.is_empty() {
            results.push(json!({
                "title": title,
                "url": href,
                "snippet": snippet,
            }));
        }
        cursor = tag_end + 1 + close_a_rel + 4;
    }

    results
}

fn search_ddg_html(query: &str, max_results: usize) -> Result<Value, String> {
    let client = http_client(12)?;
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        percent_encode(query)
    );
    let html = client
        .get(&url)
        .send()
        .map_err(|e| format!("DDG_HTTP_ERROR: {e}"))?
        .text()
        .map_err(|e| format!("DDG_TEXT_ERROR: {e}"))?;
    let results = parse_ddg_html_results(&html, max_results);
    if results.is_empty() {
        return Err("DDG_NO_RESULTS".to_string());
    }
    Ok(json!({
        "engine": "duckduckgo_html",
        "query": query,
        "results": results,
    }))
}

fn search_wikipedia_fallback(query: &str, max_results: usize) -> Result<Value, String> {
    let client = http_client(10)?;
    let lang = if query.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
        "zh"
    } else {
        "en"
    };
    let url = format!(
        "https://{lang}.wikipedia.org/w/api.php?action=opensearch&search={}&limit={}&format=json",
        percent_encode(query),
        max_results
    );
    let data: Value = client
        .get(&url)
        .send()
        .map_err(|e| format!("WIKI_HTTP_ERROR: {e}"))?
        .json()
        .map_err(|e| format!("WIKI_PARSE_ERROR: {e}"))?;
    let titles = data.get(1).and_then(Value::as_array);
    let descs = data.get(2).and_then(Value::as_array);
    let urls = data.get(3).and_then(Value::as_array);
    let mut results = Vec::new();
    if let Some(t_arr) = titles {
        for (i, t) in t_arr.iter().enumerate() {
            results.push(json!({
                "title": t.as_str().unwrap_or(""),
                "url": urls.and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or(""),
                "snippet": descs.and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or(""),
            }));
        }
    }
    Ok(json!({
        "engine": "wikipedia_opensearch",
        "query": query,
        "results": results,
    }))
}

pub fn web_search(data_dir: Option<&Path>, query: &str, max_results: usize) -> Result<Value, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("SEARCH_QUERY_REQUIRED".to_string());
    }
    let limit = max_results.clamp(1, 10);

    if let Some(tavily_key) = resolve_vault_tavily_key(data_dir) {
        if let Ok(res) = search_tavily(query, limit, &tavily_key) {
            return Ok(res);
        }
    }

    if let Ok(res) = search_ddg_html(query, limit) {
        return Ok(res);
    }

    search_wikipedia_fallback(query, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_duckduckgo_html_results_cleanly() {
        let sample = r##"
        <div class="result">
          <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fdocs%3Fa%3D1&amp;rut=123">Example <b>Docs</b></a>
          <a class="result__snippet" href="#">Fast Rust &amp; Web guide for builders.</a>
        </div>
        <div class="result">
          <a class="result__a" href="https://bobbik.org/guide">Bob Guide</a>
          <div class="result__snippet">Personal assistant architecture.</div>
        </div>
        "##;
        let parsed = parse_ddg_html_results(sample, 5);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0]["title"], "Example Docs");
        assert_eq!(parsed[0]["url"], "https://example.com/docs?a=1");
        assert_eq!(parsed[0]["snippet"], "Fast Rust & Web guide for builders.");
        assert_eq!(parsed[1]["url"], "https://bobbik.org/guide");
    }

    #[test]
    fn wmo_weather_codes_map_to_bilingual_labels() {
        assert_eq!(wmo_condition(0), ("晴", "Clear sky"));
        assert_eq!(wmo_condition(63), ("中雨", "Moderate rain"));
        assert_eq!(wmo_condition(71), ("小雪", "Slight snow"));
    }
}
