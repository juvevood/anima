use serde_json::{Value, json};
pub mod watch;
use std::{io::Write, process::{Command, Stdio}};

pub fn chat_args(message: &str) -> Option<&str> {
    let text = message.trim().trim_end_matches(['?', '？', '。', '！', '!']);
    let (command, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    if command == "/天气" {
        return Some(args.trim());
    }
    let text = text.strip_prefix("帮我").unwrap_or(text);
    let text = text.strip_prefix("查一下").or_else(|| text.strip_prefix("查查")).unwrap_or(text);
    let text = text.strip_suffix("怎么样").or_else(|| text.strip_suffix("如何")).unwrap_or(text);
    match text {
        "天气" | "本地天气" | "当前天气" | "今天天气" | "今天的天气" | "现在天气" => Some(""),
        "天气预报" | "明天天气" | "明天的天气" | "未来几天天气" => Some("--forecast"),
        _ => None,
    }
}

pub fn enabled() -> bool {
    crate::cognition::config_section("amap").is_some_and(|c| {
        c["api_key"].as_str().is_some_and(|s| !s.trim().is_empty())
    })
}

pub fn tool(responses: bool) -> Value {
    let mut function = json!({
        "name":"get_weather",
        "description":"查询中国城市天气。天气问题和相关追问须先查询，沿用对话中的城市，未指定地点时用本地。实况用 current，今天及未来三天的预报用 forecast。只按返回数据回答，失败或超出范围时不要猜测。",
        "parameters":{"type":"object","properties":{
            "city":{"type":"string","description":"中文城市名，如成都市；本地用空字符串"},
            "mode":{"type":"string","enum":["current","forecast"]}
        },"required":["city","mode"],"additionalProperties":false}
    });
    if responses {
        function["type"] = json!("function");
        function
    } else {
        json!({"type":"function","function":function})
    }
}

fn valid_name(city: &str) -> bool {
    !city.is_empty() && city.chars().count() <= 32 && city.chars().all(|c| ('一'..='鿿').contains(&c))
}

pub fn call(function: &Value) -> Result<String, String> {
    if function["name"] != "get_weather" { return Err("不支持的工具".into()); }
    let args: Value = serde_json::from_str(function["arguments"].as_str().unwrap_or_default())
        .map_err(|_| "天气工具参数无效")?;
    let city = args["city"].as_str().ok_or("缺少城市参数")?.trim();
    if !city.is_empty() && !valid_name(city) && !valid_code(city) {
        return Err("请提供中文城市名".into());
    }
    match args["mode"].as_str() {
        Some("current") => query(city),
        Some("forecast") => query(&format!("{city} --forecast")),
        _ => Err("未知天气类型".into()),
    }
}

fn request(key: &str, url: &str) -> Result<Value, String> {
    // Feed the key through stdin so it isn't exposed in the process list.
    let mut command = Command::new("curl");
    command.args(["-q", "-fsG", "--max-time", "10", "--data-urlencode", "key@-"]);
    let url = if let Some((base, keyword)) = url.split_once("&keywords=") {
        command.args(["--data-urlencode", &format!("keywords={keyword}")]);
        base
    } else { url };
    let mut child = command.arg(url)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()
        .map_err(|_| "无法启动 curl")?;
    let sent = child.stdin.take().unwrap().write_all(key.as_bytes());
    let output = child.wait_with_output().map_err(|_| "高德请求失败")?;
    if sent.is_err() || !output.status.success() {
        return Err("无法连接高德服务，请检查网络后重试".into());
    }
    let data: Value = serde_json::from_slice(&output.stdout).map_err(|_| "高德响应格式异常")?;
    if data["status"] != "1" {
        return Err(format!("高德请求失败：{}", data["info"].as_str().unwrap_or("未知错误")));
    }
    Ok(data)
}

fn local_code(get: impl Fn(&str) -> Result<Value, String>) -> Result<String, String> {
    get("https://restapi.amap.com/v3/ip")?["adcode"].as_str().filter(|s| valid_code(s))
        .map(str::to_owned).ok_or_else(|| "无法通过 IP 定位，请指定六位城市编码，例如 /天气 330100".into())
}

fn valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

pub fn query(args: &str) -> Result<String, String> {
    let config = crate::cognition::config_section("amap").unwrap_or_default();
    let key = config["api_key"].as_str().map(str::trim).filter(|s| !s.is_empty())
        .ok_or("请在 config.json 中配置高德 Web 服务密钥 amap.api_key")?;
    let city = config["city_adcode"].as_str().unwrap_or_default().trim();
    if !city.is_empty() && args.split_whitespace().all(|s| matches!(s, "预报" | "--forecast")) {
        if !valid_code(city) { return Err("amap.city_adcode 需要六位行政区编码".into()); }
        return lookup(&format!("{city} {args}"), |url| request(key, url));
    }
    lookup(args, |url| request(key, url))
}

fn lookup(args: &str, get: impl Fn(&str) -> Result<Value, String>) -> Result<String, String> {
    let mut city = None;
    let mut forecast = false;
    for arg in args.split_whitespace() {
        match arg {
            "--forecast" | "预报" if !forecast => forecast = true,
            name if city.is_none() && (valid_code(name) || valid_name(name)) => city = Some(name),
            _ => return Err("用法：weather [城市名或编码] [--forecast] 或 /天气 [城市名或编码] [预报]".into()),
        }
    }
    let code = match city {
        Some(code) if valid_code(code) => code.to_owned(),
        Some(name) => {
            let location = get(&format!("https://restapi.amap.com/v3/config/district?subdistrict=0&keywords={name}"))?;
            let matches = location["districts"].as_array().ok_or("未找到该城市")?;
            let mut exact = matches.iter().filter(|d| d["name"].as_str().is_some_and(|n| {
                n == name || n.strip_suffix('市') == Some(name)
            }));
            let district = exact.next().ok_or("未找到该城市，请提供完整行政区名称或六位编码")?;
            if exact.next().is_some() { return Err("存在同名地区，请指定六位城市编码".into()); }
            district["adcode"].as_str().filter(|s| valid_code(s)).ok_or("城市编码无效")?.to_owned()
        }
        None => local_code(&get)?,
    };
    let mode = if forecast { "all" } else { "base" };
    let data = get(&format!("https://restapi.amap.com/v3/weather/weatherInfo?city={code}&extensions={mode}"))?;
    let report = &data[if forecast { "forecasts" } else { "lives" }][0];
    let mut result = format!("{}（{} 发布）", field(report, "city")?, field(report, "reporttime")?);
    if forecast {
        let days = report["casts"].as_array().filter(|days| !days.is_empty()).ok_or("暂无天气预报")?;
        for day in days {
            result.push_str(&format!("\n{} 白天 {} {}°C，夜间 {} {}°C",
                field(day, "date")?, field(day, "dayweather")?, field(day, "daytemp")?,
                field(day, "nightweather")?, field(day, "nighttemp")?));
        }
    } else {
        result.push_str(&format!("\n{}，{}°C，湿度 {}%",
            field(report, "weather")?, field(report, "temperature")?, field(report, "humidity")?));
    }
    Ok(result)
}

fn field<'a>(record: &'a Value, name: &str) -> Result<&'a str, String> {
    record[name].as_str().filter(|s| !s.is_empty()).ok_or_else(|| "暂无完整天气数据".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn current_weather_uses_ip() {
        let result = lookup(chat_args("今天天气怎么样？").unwrap(), |url| {
            if url.ends_with("/ip") { return Ok(json!({"adcode":"330100"})); }
            assert!(url.ends_with("city=330100&extensions=base"));
            Ok(json!({"lives":[{"city":"杭州市","reporttime":"10:00","weather":"晴","temperature":"8","humidity":"60"}]}))
        }).unwrap();
        assert!(result.contains("晴，8°C，湿度 60%"));
    }

    #[test]
    fn explicit_forecast_skips_ip() {
        let result = lookup(chat_args("/天气 330100 预报").unwrap(), |url| {
            assert!(url.ends_with("city=330100&extensions=all"));
            Ok(json!({"forecasts":[{"city":"杭州市","reporttime":"10:00","casts":[
                {"date":"12-16","dayweather":"晴","daytemp":"8","nightweather":"雨","nighttemp":"2"}
            ]}]}))
        }).unwrap();
        assert!(result.contains("白天 晴 8°C，夜间 雨 2°C"));
    }

    #[test]
    fn named_city_resolves_before_forecast() {
        let result = lookup("成都 预报", |url| {
            if url.ends_with("keywords=成都") {
                return Ok(json!({"districts":[{"name":"成都市","adcode":"510100"}]}));
            }
            assert!(url.ends_with("city=510100&extensions=all"));
            Ok(json!({"forecasts":[]}))
        });
        assert_eq!(result.unwrap_err(), "暂无完整天气数据");
    }

    #[test]
    fn rejects_missing_or_invalid_location() {
        assert!(lookup("", |url| {
            assert!(url.ends_with("/ip"));
            Ok(json!({"adcode":[]}))
        }).is_err());
        assert!(lookup("330100&key=x", |_| unreachable!()).is_err());
        assert!(lookup("330100", |_| Ok(json!({"lives":[]}))).is_err());
        assert_eq!(chat_args("我喜欢今天的天气"), None);
    }
}
