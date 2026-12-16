use super::{field, valid_code, request};
use chrono::{NaiveDateTime, Utc};
use serde_json::Value;
use std::{process::Command, sync::mpsc, thread};

#[derive(Default)]
pub struct Watch {
    city: String,
    next: i64,
    receiver: Option<mpsc::Receiver<Result<Vec<Risk>, String>>>,
    shown: Vec<(String, i64)>,
    queued: Vec<String>,
}

struct Risk {
    id: String,
    text: String,
}

impl Watch {
    // Called from the desktop sampling loop. Network work never blocks that loop.
    pub fn tick(&mut self, now: i64) -> Option<Option<String>> {
        let config = crate::cognition::config_section("amap").unwrap_or_default();
        let key = config["api_key"].as_str().unwrap_or_default().trim();
        let city = config["city_adcode"].as_str().unwrap_or_default().trim();
        if config["weather_reminders"] != true || !valid_code(city) || key.is_empty() || !crate::cognition::reminders_enabled() {
            let clear = !self.queued.is_empty();
            *self = Self::default();
            return clear.then_some(None);
        }
        let changed = self.city != city;
        if changed {
            *self = Self { city: city.to_owned(), ..Self::default() };
        }
        if let Some(rx) = &self.receiver {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(_) => Err("天气检查线程已退出".into()),
            };
            self.receiver = None;
            match result {
                Ok(risks) => return Some(self.prepare(risks, now)),
                Err(e) => eprintln!("Anima: {e}"),
            }
        }
        if now >= self.next {
            self.next = now + 3600;
            let (tx, rx) = mpsc::channel();
            self.receiver = Some(rx);
            let key = key.to_owned();
            let city = city.to_owned();
            thread::spawn(move || { let _ = tx.send(check(&key, &city)); });
        }
        changed.then_some(None)
    }

    fn prepare(&mut self, risks: Vec<Risk>, now: i64) -> Option<String> {
        self.shown.retain(|(_, until)| *until > now);
        self.queued.clear();
        let mut messages = Vec::new();
        for risk in risks {
            if self.shown.iter().any(|(id, _)| id == &risk.id) { continue; }
            self.queued.push(risk.id);
            messages.push(risk.text);
        }
        if messages.is_empty() { return None; }
        let mut body = messages.iter().take(2).cloned().collect::<Vec<_>>().join("\n");
        if messages.len() > 2 { body.push_str(&format!("\n另有 {} 项，请留意当地气象台消息。", messages.len()-2)); }
        Some(body)
    }

    pub fn sent(&mut self, now: i64) {
        self.shown.extend(self.queued.drain(..).map(|id| (id, now + 6 * 3600)));
    }
}

fn check(key: &str, code: &str) -> Result<Vec<Risk>, String> {
    let mut risks = Vec::new();
    let now = Utc::now().naive_utc() + chrono::Duration::hours(8);
    match warnings(code, now) {
        Ok(items) => risks.extend(items),
        Err(e) => eprintln!("Anima: {e}"),
    }
    let url = format!("https://restapi.amap.com/v3/weather/weatherInfo?city={code}&extensions=base");
    match request(key, &url).and_then(|data| {
        let live = &data["lives"][0];
        if live["adcode"] != code { return Err("天气实况与固定城市不符".into()); }
        conditions(live, now)
    }) {
        Ok(Some(risk)) => risks.push(risk),
        Ok(None) => {}
        Err(e) => eprintln!("Anima: {e}"),
    }
    Ok(risks)
}

fn recent(time: &str, format: &str, now: NaiveDateTime) -> bool {
    NaiveDateTime::parse_from_str(time, format).is_ok_and(|t| (0..7200).contains(&(now-t).num_seconds()))
}

fn conditions(live: &Value, now: NaiveDateTime) -> Result<Option<Risk>, String> {
    if !recent(field(live, "reporttime")?, "%Y-%m-%d %H:%M:%S", now) {
        return Err("高德天气实况已过期".into());
    }
    let city = field(live, "city")?;
    let sky = field(live, "weather")?;
    let temp = field(live, "temperature")?;
    let degrees = temp.parse::<f32>().map_err(|_| "气温无效")?;
    let wind = live["windpower"].as_str().unwrap_or_default();
    let strong = wind.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse::<u8>().ok()).any(|v| v >= 6);
    let has = |words: &[&str]| words.iter().any(|w| sky.contains(w));
    let (kind, advice) = if has(&["雷", "冰雹", "台风", "龙卷"]) {
        (sky, "先在室内避一避，等天气缓和了再出门吧。")
    } else if has(&["暴雨", "大雨", "强阵雨"]) {
        (sky, "路上可能有积水，出门别赶，尽量绕开低洼路段。")
    } else if has(&["大雪", "暴雪", "冻雨", "结冰"]) {
        (sky, "路面可能湿滑，出门穿双防滑的鞋，慢慢走。")
    } else if has(&["雾", "霾", "沙尘", "扬沙"]) {
        (sky, "出门多留点时间，路上慢一点，别着急。")
    } else if strong || has(&["大风", "烈风", "暴风"]) {
        ("大风", "外面风大，记得关好窗，出门避开临时搭建物。")
    } else if degrees >= 35.0 {
        ("高温", "今天很热，记得补水，尽量避开正午的太阳。")
    } else if degrees <= -5.0 {
        ("低温", "外面很冷，出门把围巾和手套带上吧。")
    } else { return Ok(None); };
    Ok(Some(Risk { id: format!("{city}:{kind}"), text: format!("{city}现在{sky}，{temp}°C。{advice}") }))
}

fn warnings(code: &str, now: NaiveDateTime) -> Result<Vec<Risk>, String> {
    let output = Command::new("curl").args(["-q", "-fs", "--max-time", "12",
        "https://www.nmc.cn/rest/findAlarm?pageNo=1&pageSize=2000"])
        .output().map_err(|_| "无法启动预警查询")?;
    if !output.status.success() { return Err("中央气象台预警查询失败".into()); }
    let data: Value = serde_json::from_slice(&output.stdout).map_err(|_| "预警数据无效")?;
    let list = data["data"]["page"]["list"].as_array().ok_or("缺少预警列表")?;
    let mut items: Vec<_> = list.iter().filter_map(|item| warning(item, code, now)).collect();
    items.sort_by_key(|item| ["红色","橙色","黄色"].iter().position(|s| item.text.contains(s)).unwrap_or(3));
    Ok(items)
}

fn warning(item: &Value, code: &str, now: NaiveDateTime) -> Option<Risk> {
    let id = item["alertid"].as_str()?;
    let title = item["title"].as_str()?;
    let time = item["issuetime"].as_str()?;
    // Alert IDs start with the issuing district. Municipalities span multiple prefecture prefixes.
    let region = if code.ends_with("0000") && matches!(&code[..2], "11"|"12"|"31"|"50") { &code[..2] }
        else if code.ends_with("00") && !matches!(&code[2..4], "90"|"99") { &code[..4] }
        else { code };
    if !id.starts_with(region) || !title.contains("预警") || title.contains("解除")
        || !recent(time, "%Y/%m/%d %H:%M", now) { return None; }
    Some(Risk { id: id.into(), text: format!("{} {title}。如果你在附近，先看看当地最新指引再出门吧。", time.get(11..)?) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> NaiveDateTime { "2026-12-16T15:00:00".parse().unwrap() }

    #[test]
    fn local_recent_warnings_only() {
        let chengdu = json!({"alertid":"51010741600000_20261216143100",
            "issuetime":"2026/12/16 14:31", "title":"成都市武侯区气象台发布暴雨黄色预警信号"});
        assert!(warning(&chengdu, "510100", now()).is_some());
        assert!(warning(&chengdu, "330100", now()).is_none());
        assert!(warning(&chengdu, "510700", now()).is_none());
        let mut item = json!({"alertid":"33011041600000_20261216143100",
            "issuetime":"2026/12/16 14:31", "title":"杭州市余杭区气象台发布道路结冰黄色预警信号"});
        assert!(warning(&item, "330100", now()).unwrap().text.contains("余杭区"));
        assert!(warning(&item, "330200", now()).is_none());
        assert!(warning(&item, "330100", now()+chrono::Duration::hours(2)).is_none());
        item["title"] = json!("解除道路结冰黄色预警信号");
        assert!(warning(&item, "330100", now()).is_none());
    }

    #[test]
    fn only_recent_hazardous_conditions() {
        let mut live = json!({"city":"杭州","weather":"晴","temperature":"21","windpower":"≤3",
            "reporttime":"2026-12-16 14:00:00"});
        assert!(conditions(&live, now()).unwrap().is_none());
        for (sky, temp, wind) in [("暴雨","20","3"),("晴","35","3"),("阴","-5","3"),("阴","20","5-6")] {
            live["weather"] = json!(sky);
            live["temperature"] = json!(temp);
            live["windpower"] = json!(wind);
            assert!(conditions(&live, now()).unwrap().is_some());
        }
        assert!(conditions(&live, now()+chrono::Duration::hours(1)).is_err());
    }

    #[test]
    fn cooldown_begins_at_delivery_and_allows_new_warnings() {
        let mut watch = Watch::default();
        let risk = |s: &str| Risk { id:s.into(), text:s.into() };
        assert!(watch.prepare(vec![risk("大雨")], 0).is_some());
        assert!(watch.prepare(vec![risk("大雨")], 3600).is_some());
        watch.sent(3600);
        assert!(watch.prepare(vec![risk("大雨")], 7200).is_none());
        assert_eq!(watch.prepare(vec![risk("大雨"),risk("暴雨")], 10800).unwrap(), "暴雨");
        assert!(watch.prepare(vec![risk("大雨")], 7*3600).is_some());
    }
}
