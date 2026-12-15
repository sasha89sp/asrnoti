use reqwest::blocking::Client;
use reqwest::{Proxy, Url};
use serde::Deserialize;
use serde_json::Value;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::time::Duration;

const WEB_TIMEOUT_SECS: u64 = 12;
const MAX_FETCH_BYTES: usize = 512 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebToolCall {
    GetWeather { city: String, days: u8 },
    WebSearch { query: String },
    FetchUrl { url: String },
}

#[derive(Debug, Deserialize)]
struct WebToolDto {
    #[serde(default)]
    tool: String,
    #[serde(default)]
    city: String,
    #[serde(default)]
    days: Option<u8>,
    #[serde(default)]
    query: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    tool_call: Option<Box<WebToolDto>>,
}

fn build_web_client(proxy_url: &str) -> Result<Client, String> {
    let mut b = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(WEB_TIMEOUT_SECS))
        .timeout(Duration::from_secs(WEB_TIMEOUT_SECS + 5));
    let p = proxy_url.trim();
    if !p.is_empty() {
        let proxy = Proxy::all(p).map_err(|e| format!("Некорректный прокси: {e}"))?;
        b = b.proxy(proxy);
    }
    b.build().map_err(|e| format!("Ошибка HTTP-клиента: {e}"))
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_v4(mapped);
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // Unique local
                || (seg[0] & 0xffc0) == 0xfe80 // Link-local
        }
    }
}

fn is_forbidden_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        || (o[0] == 100 && (64..=127).contains(&o[1])) // Carrier-grade NAT 100.64.0.0/10
}

/// Validates an external URL strictly against SSRF (HTTP/HTTPS only, no localhost/private/link-local IPs).
pub fn validate_public_http_url(raw: &str, has_proxy: bool) -> Result<Url, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("Некорректный URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Разрешены только HTTP/HTTPS адреса".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("В URL отсутствует домен".into());
    };
    let low = host.to_ascii_lowercase();
    if low == "localhost"
        || low.ends_with(".localhost")
        || low.ends_with(".local")
        || low.ends_with(".internal")
    {
        return Err("Доступ к локальным и внутренним адресам запрещён".into());
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        if is_forbidden_ip(ip) {
            return Err("Доступ к приватным IP-адресам запрещён".into());
        }
    } else if !has_proxy {
        let port = parsed.port_or_known_default().unwrap_or(443);
        if let Ok(addrs) = (host, port).to_socket_addrs() {
            for addr in addrs {
                if is_forbidden_ip(addr.ip()) {
                    return Err("Домен указывает на приватный/локальный IP".into());
                }
            }
        }
    }
    Ok(parsed)
}

/// Fetches real weather forecast for `city` (`1..=7` days) via Open-Meteo (zero API key required).
pub fn fetch_weather_open_meteo(city: &str, days: u8, proxy_url: &str) -> Result<String, String> {
    let clean_city = city.trim();
    if clean_city.is_empty() {
        return Err("Не указан город для прогноза погоды".into());
    }
    let client = build_web_client(proxy_url)?;
    let mut geo_place: Option<Value> = None;
    for lang in ["ru", "en"] {
        let resp = client
            .get("https://geocoding-api.open-meteo.com/v1/search")
            .query(&[("name", clean_city), ("count", "1"), ("language", lang), ("format", "json")])
            .send()
            .map_err(|e| format!("Ошибка геокодера погоды: {e}"))?;
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<Value>() {
                if let Some(first) = v.get("results").and_then(|r| r.as_array()).and_then(|a| a.first()) {
                    geo_place = Some(first.clone());
                    break;
                }
            }
        }
    }
    let place = geo_place.ok_or_else(|| format!("Город «{clean_city}» не найден в базе погоды"))?;
    let lat = place.get("latitude").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let lon = place.get("longitude").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let place_name = place.get("name").and_then(|v| v.as_str()).unwrap_or(clean_city);
    let country = place.get("country").and_then(|v| v.as_str()).unwrap_or("");

    let forecast_days = days.clamp(1, 7).to_string();
    let f_resp = client
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[
            ("latitude", lat.to_string()),
            ("longitude", lon.to_string()),
            ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m".into()),
            ("daily", "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,wind_speed_10m_max".into()),
            ("timezone", "auto".into()),
            ("forecast_days", forecast_days),
        ])
        .send()
        .map_err(|e| format!("Ошибка сервиса погоды Open-Meteo: {e}"))?;
    if !f_resp.status().is_success() {
        return Err(format!("Open-Meteo HTTP {}", f_resp.status().as_u16()));
    }
    let fv: Value = f_resp.json().map_err(|e| format!("JSON погоды: {e}"))?;
    let mut out = if country.is_empty() {
        format!("Погода: {place_name}\n")
    } else {
        format!("Погода: {place_name} ({country})\n")
    };
    if let Some(cur) = fv.get("current") {
        let t = cur.get("temperature_2m").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let feels = cur.get("apparent_temperature").and_then(|v| v.as_f64()).unwrap_or(t);
        let hum = cur.get("relative_humidity_2m").and_then(|v| v.as_i64()).unwrap_or(0);
        let wind = cur.get("wind_speed_10m").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let code = cur.get("weather_code").and_then(|v| v.as_i64()).unwrap_or(0);
        out.push_str(&format!(
            "Сейчас: {:.1}°C (ощущается {:.1}°C), {}, влажность {}%, ветер {:.1} км/ч\n",
            t, feels, wmo_code_ru(code), hum, wind
        ));
    }
    if let Some(daily) = fv.get("daily") {
        let dates = daily.get("time").and_then(|v| v.as_array());
        let tmax = daily.get("temperature_2m_max").and_then(|v| v.as_array());
        let tmin = daily.get("temperature_2m_min").and_then(|v| v.as_array());
        let codes = daily.get("weather_code").and_then(|v| v.as_array());
        let precip = daily.get("precipitation_probability_max").and_then(|v| v.as_array());
        let winds = daily.get("wind_speed_10m_max").and_then(|v| v.as_array());
        if let Some(ds) = dates {
            out.push_str("Прогноз по дням:\n");
            for (idx, d_val) in ds.iter().enumerate() {
                let d_str = d_val.as_str().unwrap_or("");
                let day_tag = match idx {
                    0 => "Сегодня",
                    1 => "Завтра",
                    2 => "Послезавтра",
                    _ => "День",
                };
                let lo = tmin.and_then(|a| a.get(idx)).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let hi = tmax.and_then(|a| a.get(idx)).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let w = codes.and_then(|a| a.get(idx)).and_then(|v| v.as_i64()).unwrap_or(0);
                let pr = precip.and_then(|a| a.get(idx)).and_then(|v| v.as_i64()).unwrap_or(0);
                let ws = winds.and_then(|a| a.get(idx)).and_then(|v| v.as_f64()).unwrap_or(0.0);
                out.push_str(&format!(
                    "- {day_tag} ({d_str}): {:.0}..{:.0}°C, {}, осадки до {}%, ветер до {:.0} км/ч\n",
                    lo, hi, wmo_code_ru(w), pr, ws
                ));
            }
        }
    }
    Ok(out)
}

fn wmo_code_ru(code: i64) -> &'static str {
    match code {
        0 => "Ясно",
        1 => "Малооблачно",
        2 => "Переменная облачность",
        3 => "Пасмурно",
        45 | 48 => "Туман",
        51 | 53 | 55 | 56 | 57 => "Морось",
        61 | 63 | 65 | 80 | 81 | 82 => "Дождь",
        66 | 67 => "Ледяной дождь",
        71 | 73 | 75 | 77 | 85 | 86 => "Снег",
        95 | 96 | 99 => "Гроза",
        _ => "Облачно",
    }
}

/// Performs live web search via DuckDuckGo HTML with Wikipedia API fallback (zero API key required).
pub fn search_web_free(query: &str, proxy_url: &str) -> Result<String, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Пустой поисковый запрос".into());
    }
    let client = build_web_client(proxy_url)?;
    let mut results = Vec::<String>::new();

    if let Ok(resp) = client
        .post("https://html.duckduckgo.com/html/")
        .form(&[("q", q), ("kl", "ru-ru")])
        .send()
    {
        if resp.status().is_success() {
            if let Ok(html) = resp.text() {
                results = parse_duckduckgo_html(&html);
            }
        }
    }

    if results.is_empty() {
        if let Ok(resp) = client
            .get("https://ru.wikipedia.org/w/api.php")
            .query(&[
                ("action", "query"),
                ("list", "search"),
                ("srsearch", q),
                ("srlimit", "5"),
                ("utf8", ""),
                ("format", "json"),
            ])
            .send()
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>() {
                    if let Some(arr) = v.pointer("/query/search").and_then(|s| s.as_array()) {
                        for item in arr.iter().take(5) {
                            let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("");
                            let snip_raw = item.get("snippet").and_then(|s| s.as_str()).unwrap_or("");
                            let snip = strip_html_tags(snip_raw);
                            if !title.is_empty() {
                                results.push(format!("- {title}: {snip}"));
                            }
                        }
                    }
                }
            }
        }
    }

    if results.is_empty() {
        Ok(format!("По запросу «{q}» точных сниппетов не найдено."))
    } else {
        Ok(format!("Результаты поиска по запросу «{q}»:\n{}", results.join("\n")))
    }
}

fn parse_duckduckgo_html(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in html.split("result__title").skip(1).take(6) {
        let href = extract_attr_value(chunk, "href=\"").unwrap_or_default();
        let clean_url = decode_ddg_redirect(&href);
        let title_raw = chunk.split("</a>").next().unwrap_or("");
        let title = decode_html_entities(&strip_html_tags(title_raw));
        let snippet = chunk
            .split("result__snippet")
            .nth(1)
            .and_then(|s| s.split('>').nth(1))
            .and_then(|s| s.split("</a>").next())
            .map(|s| decode_html_entities(&strip_html_tags(s)))
            .unwrap_or_default();
        if !title.trim().is_empty() {
            if clean_url.is_empty() {
                out.push(format!("- {}: {}", title.trim(), snippet.trim()));
            } else {
                out.push(format!("- {} ({}): {}", title.trim(), clean_url, snippet.trim()));
            }
        }
    }
    out
}

fn extract_attr_value<'a>(s: &'a str, marker: &str) -> Option<&'a str> {
    let start = s.find(marker)? + marker.len();
    let end = s[start..].find('"')?;
    Some(&s[start..start + end])
}

fn decode_ddg_redirect(raw: &str) -> String {
    if let Some(pos) = raw.find("uddg=") {
        let tail = raw[pos + 5..].split('&').next().unwrap_or("");
        return percent_decode(tail);
    }
    if raw.starts_with("http") { raw.to_string() } else { String::new() }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex_str, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Fetches a public HTTP(S) page (bounded to 512 KB, SSRF-checked) and returns plain readable text.
pub fn fetch_webpage_text(raw_url: &str, proxy_url: &str) -> Result<String, String> {
    let url = validate_public_http_url(raw_url, !proxy_url.trim().is_empty())?;
    let client = build_web_client(proxy_url)?;
    let mut resp = client
        .get(url.as_str())
        .send()
        .map_err(|e| format!("Ошибка загрузки {raw_url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Страница вернула HTTP {}", resp.status().as_u16()));
    }
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 8192];
    while buf.len() < MAX_FETCH_BYTES {
        let Ok(n) = resp.read(&mut chunk) else { break };
        if n == 0 { break; }
        let take = n.min(MAX_FETCH_BYTES - buf.len());
        buf.extend_from_slice(&chunk[..take]);
    }
    let body = String::from_utf8_lossy(&buf);
    let clean = decode_html_entities(&strip_html_tags(&strip_script_style_blocks(&body)));
    let collapsed: String = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = collapsed.chars().take(6500).collect();
    if clipped.is_empty() {
        Ok(format!("Страница {raw_url} не содержит текстового содержимого."))
    } else {
        Ok(format!("Содержимое {raw_url}:\n{clipped}"))
    }
}

fn strip_script_style_blocks(raw: &str) -> String {
    let mut work = raw.to_string();
    for (open, close) in [("<script", "</script>"), ("<style", "</style>"), ("<noscript", "</noscript>")] {
        loop {
            let low = work.to_ascii_lowercase();
            let Some(s) = low.find(open) else { break };
            if let Some(e_rel) = low[s..].find(close) {
                work.replace_range(s..s + e_rel + close.len(), " ");
            } else {
                work.truncate(s);
                break;
            }
        }
    }
    work
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        if ch == '<' {
            in_tag = true;
            out.push(' ');
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&laquo;", "«")
        .replace("&raquo;", "»")
}

/// Attempts to parse a `{"tool_call":{...}}` or `{"tool":"..."}` web request emitted by a model.
pub fn parse_web_tool_call(raw: &str) -> Option<WebToolCall> {
    let no_think = crate::ai_response_clean::strip_think_blocks(raw);
    let cleaned = crate::ai_assistant::strip_markdown_code_fences(&no_think);
    let start = cleaned.find('{')?;
    let end = cleaned.rfind('}')?;
    if end <= start {
        return None;
    }
    let dto = serde_json::from_str::<WebToolDto>(&cleaned[start..=end]).ok()?;
    let inner = dto.tool_call.map(|b| *b).unwrap_or(dto);
    match inner.tool.trim().to_ascii_lowercase().as_str() {
        "get_weather" | "weather" if !inner.city.trim().is_empty() => Some(WebToolCall::GetWeather {
            city: inner.city.trim().to_string(),
            days: inner.days.unwrap_or(3).clamp(1, 7),
        }),
        "web_search" | "search" if !inner.query.trim().is_empty() => {
            Some(WebToolCall::WebSearch { query: inner.query.trim().to_string() })
        }
        "fetch_url" | "open_url" | "read_url" if !inner.url.trim().is_empty() => {
            Some(WebToolCall::FetchUrl { url: inner.url.trim().to_string() })
        }
        _ => None,
    }
}

/// Executes a parsed `WebToolCall` synchronously with SSRF safety and returns `(status_label, result_text)`.
pub fn execute_web_tool_call(call: &WebToolCall, proxy_url: &str) -> (String, String) {
    match call {
        WebToolCall::GetWeather { city, days } => {
            let label = format!("Погода: {city}");
            let body = fetch_weather_open_meteo(city, *days, proxy_url)
                .unwrap_or_else(|e| format!("Не удалось получить погоду для «{city}»: {e}"));
            (label, body)
        }
        WebToolCall::WebSearch { query } => {
            let label = format!("Поиск: {query}");
            let body = search_web_free(query, proxy_url)
                .unwrap_or_else(|e| format!("Не удалось выполнить поиск «{query}»: {e}"));
            (label, body)
        }
        WebToolCall::FetchUrl { url } => {
            let label = format!("Чтение: {url}");
            let body = fetch_webpage_text(url, proxy_url)
                .unwrap_or_else(|e| format!("Не удалось открыть {url}: {e}"));
            (label, body)
        }
    }
}

/// Returns concise system instructions enabling live internet tools for local LLM chat turns.
pub fn web_tools_system_hint() -> &'static str {
    "У ТЕБЯ ЕСТЬ ДОСТУП В ИНТЕРНЕТ! Никогда не пиши, что у тебя нет доступа в интернет.\n\
     Если для ответа нужны свежие данные, факты или прогноз погоды — перед финальным ответом верни ТОЛЬКО один JSON-объект:\n\
     • Погода: {\"tool_call\":{\"tool\":\"get_weather\",\"city\":\"Москва\",\"days\":3}}\n\
     • Поиск в сети: {\"tool_call\":{\"tool\":\"web_search\",\"query\":\"запрос\"}}\n\
     • Открыть ссылку: {\"tool_call\":{\"tool\":\"fetch_url\",\"url\":\"https://...\"}}\n\
     Если в вопросе про погоду не указан город и его нет в заметках — честно уточни город у пользователя.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_ssrf_private_and_local_targets() {
        assert!(validate_public_http_url("http://127.0.0.1:8080/x", false).is_err());
        assert!(validate_public_http_url("http://192.168.1.1/", false).is_err());
        assert!(validate_public_http_url("http://localhost:11434/api", false).is_err());
        assert!(validate_public_http_url("file:///etc/passwd", false).is_err());
        assert!(validate_public_http_url("https://api.open-meteo.com/v1/forecast", true).is_ok());
    }

    #[test]
    fn parses_web_tool_json_payloads() {
        let raw = "<think>нужна погода</think>\n```json\n{\"tool_call\":{\"tool\":\"get_weather\",\"city\":\"Казань\",\"days\":3}}\n```";
        assert_eq!(
            parse_web_tool_call(raw),
            Some(WebToolCall::GetWeather { city: "Казань".into(), days: 3 })
        );
    }
}
