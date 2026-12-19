//! Units (worked out here) and money (one table of rates a day from open.er-api.com, kept in
//! `rates.json`; the amount and the currencies asked about never leave this PC).

use std::collections::BTreeMap;

use async_trait::async_trait;
use neo_core::Tier;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::spec;
use crate::store::JsonStore;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

/// (kind, size in the kind's base unit, singular, plural, other ways to say it)
pub type Unit = (
    &'static str,
    f64,
    &'static str,
    &'static str,
    &'static [&'static str],
);
#[rustfmt::skip]
const UNITS: &[Unit] = &[
    ("length", 0.001, "millimetre", "millimetres", &["mm", "millimeter", "millimeters"]),
    ("length", 0.01, "centimetre", "centimetres", &["cm", "cms", "centimeter", "centimeters"]),
    ("length", 1.0, "metre", "metres", &["m", "meter", "meters", "mtr"]),
    ("length", 1000.0, "kilometre", "kilometres", &["km", "kms", "kilometer", "kilometers"]),
    ("length", 0.0254, "inch", "inches", &["in", "\""]),
    ("length", 0.3048, "foot", "feet", &["ft", "'"]),
    ("length", 0.9144, "yard", "yards", &["yd", "yds"]),
    ("length", 1609.344, "mile", "miles", &["mi"]),
    ("weight", 0.000001, "milligram", "milligrams", &["mg"]),
    ("weight", 0.001, "gram", "grams", &["g", "gm", "gms", "gramme", "grammes"]),
    ("weight", 1.0, "kilogram", "kilograms", &["kg", "kgs", "kilo", "kilos"]),
    ("weight", 1000.0, "tonne", "tonnes", &["ton", "tons", "metric ton", "metric tons"]),
    ("weight", 100.0, "quintal", "quintals", &[]),
    ("weight", 0.028349523125, "ounce", "ounces", &["oz"]),
    ("weight", 0.45359237, "pound", "pounds", &["lb", "lbs"]),
    ("weight", 6.35029318, "stone", "stones", &[]),
    ("volume", 0.001, "millilitre", "millilitres", &["ml", "milliliter", "milliliters"]),
    ("volume", 1.0, "litre", "litres", &["l", "liter", "liters"]),
    ("volume", 0.2365882365, "cup", "cups", &[]),
    ("volume", 0.01478676478125, "tablespoon", "tablespoons", &["tbsp"]),
    ("volume", 0.00492892159375, "teaspoon", "teaspoons", &["tsp"]),
    ("volume", 0.0295735295625, "fluid ounce", "fluid ounces", &["fl oz"]),
    ("volume", 0.473176473, "pint", "pints", &[]),
    ("volume", 3.785411784, "gallon", "gallons", &["gal"]),
    ("speed", 1.0, "kilometre per hour", "kilometres per hour", &["kmh", "km/h", "kph", "kmph", "kilometers per hour", "km per hour"]),
    ("speed", 1.609344, "mile per hour", "miles per hour", &["mph"]),
    ("speed", 3.6, "metre per second", "metres per second", &["m/s", "meters per second"]),
    ("speed", 1.852, "knot", "knots", &[]),
    ("area", 1.0, "square metre", "square metres", &["sq m", "sqm", "square meter", "square meters"]),
    ("area", 0.09290304, "square foot", "square feet", &["sq ft", "sqft"]),
    ("area", 0.83612736, "square yard", "square yards", &["sq yd", "gaj"]),
    ("area", 1000000.0, "square kilometre", "square kilometres", &["sq km", "square kilometer", "square kilometers"]),
    ("area", 4046.8564224, "acre", "acres", &[]),
    ("area", 10000.0, "hectare", "hectares", &[]),
    ("time", 1.0, "second", "seconds", &["sec", "secs"]),
    ("time", 60.0, "minute", "minutes", &["min", "mins"]),
    ("time", 3600.0, "hour", "hours", &["hr", "hrs"]),
    ("time", 86400.0, "day", "days", &[]),
    ("time", 604800.0, "week", "weeks", &[]),
    ("data", 1.0, "kilobyte", "kilobytes", &["kb"]),
    ("data", 1024.0, "megabyte", "megabytes", &["mb"]),
    ("data", 1048576.0, "gigabyte", "gigabytes", &["gb", "gigs", "gig"]),
    ("data", 1073741824.0, "terabyte", "terabytes", &["tb"]),
    // Worked out by formula; the number only says which scale it is.
    ("temperature", 0.0, "degree Celsius", "degrees Celsius", &["c", "°c", "celsius", "centigrade", "degrees c"]),
    ("temperature", 1.0, "degree Fahrenheit", "degrees Fahrenheit", &["f", "°f", "fahrenheit", "degrees f"]),
    ("temperature", 2.0, "kelvin", "kelvins", &["k"]),
];

pub fn unit(said: &str) -> Option<&'static Unit> {
    let t = said.trim().to_lowercase();
    UNITS
        .iter()
        .find(|u| u.2.to_lowercase() == t || u.3.to_lowercase() == t || u.4.contains(&t.as_str()))
}

#[rustfmt::skip]
const MONEY: &[(&str, &str, &[&str])] = &[
    ("INR", "rupees", &["rupee", "rs", "₹", "indian rupee", "indian rupees"]),
    ("USD", "US dollars", &["dollar", "dollars", "$", "us dollar", "american dollars", "bucks"]),
    ("EUR", "euros", &["euro", "€"]),
    ("GBP", "British pounds", &["pound", "pounds", "£", "british pound", "pound sterling", "pounds sterling", "quid"]),
    ("AED", "dirhams", &["dirham", "uae dirham", "uae dirhams"]),
    ("JPY", "yen", &["japanese yen", "¥"]),
    ("CNY", "yuan", &["chinese yuan", "renminbi", "rmb"]),
    ("AUD", "Australian dollars", &["australian dollar"]),
    ("CAD", "Canadian dollars", &["canadian dollar"]),
    ("SGD", "Singapore dollars", &["singapore dollar"]),
    ("HKD", "Hong Kong dollars", &["hong kong dollar"]),
    ("NZD", "New Zealand dollars", &["new zealand dollar"]),
    ("CHF", "Swiss francs", &["swiss franc", "francs"]),
    ("SAR", "Saudi riyals", &["saudi riyal", "riyal", "riyals"]),
    ("QAR", "Qatari riyals", &["qatari riyal"]),
    ("KWD", "Kuwaiti dinars", &["kuwaiti dinar", "dinar", "dinars"]),
    ("PKR", "Pakistani rupees", &["pakistani rupee"]),
    ("NPR", "Nepalese rupees", &["nepalese rupee", "nepali rupees"]),
    ("LKR", "Sri Lankan rupees", &["sri lankan rupee"]),
    ("BDT", "Bangladeshi taka", &["taka"]),
    ("THB", "Thai baht", &["baht"]),
    ("MYR", "Malaysian ringgit", &["ringgit"]),
    ("IDR", "Indonesian rupiah", &["rupiah"]),
    ("KRW", "Korean won", &["won"]),
    ("RUB", "Russian roubles", &["rouble", "roubles", "ruble", "rubles"]),
    ("ZAR", "South African rand", &["rand"]),
    ("TRY", "Turkish lira", &["lira"]),
    ("BRL", "Brazilian reais", &["reais"]),
    ("MXN", "Mexican pesos", &["mexican peso"]),
    ("SEK", "Swedish kronor", &["swedish krona"]),
    ("NOK", "Norwegian kroner", &["norwegian krone"]),
];

/// The three-letter code for a currency said as "rupees", "$" or "usd".
pub fn currency(said: &str) -> Option<&'static str> {
    let t = said.trim().to_lowercase();
    MONEY
        .iter()
        .find(|(code, name, also)| {
            code.to_lowercase() == t || name.to_lowercase() == t || also.contains(&t.as_str())
        })
        .map(|m| m.0)
}

fn money_name(code: &str) -> &str {
    MONEY.iter().find(|m| m.0 == code).map_or(code, |m| m.1)
}

/// A number fit to be spoken, and whether it had to be rounded.
pub fn nice(v: f64) -> (String, bool) {
    let digits = match v.abs() {
        a if a >= 1.0 || a == 0.0 => 2,
        a if a >= 0.01 => 4,
        _ => 8,
    };
    let s = format!("{v:.digits$}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    let back: f64 = s.parse().unwrap_or(v);
    (s, (back - v).abs() > 1e-9 * v.abs().max(1.0))
}

fn number(args: &Value, key: &str) -> ToolResult<f64> {
    args[key]
        .as_f64()
        .ok_or_else(|| ToolError::InvalidArgs(format!("missing `{key}`")))
}

pub fn convert(value: f64, from: &Unit, to: &Unit) -> Option<f64> {
    if from.0 != to.0 {
        return None;
    }
    if from.0 != "temperature" {
        return Some(value * from.1 / to.1);
    }
    let c = match from.1 as u8 {
        1 => (value - 32.0) / 1.8,
        2 => value - 273.15,
        _ => value,
    };
    Some(match to.1 as u8 {
        1 => c * 1.8 + 32.0,
        2 => c + 273.15,
        _ => c,
    })
}

pub struct UnitConvert(ToolSpec);
impl UnitConvert {
    pub fn new() -> Self {
        Self(spec(
            "convert.units",
            Tier::Benign,
            "Convert a length, weight, volume, temperature, speed, area, time or file size between units, exactly.",
            json!({
                "type": "object",
                "properties": {
                    "value": {"type": "number"},
                    "from": {"type": "string", "description": "e.g. miles"},
                    "to": {"type": "string", "description": "e.g. kilometres"}
                },
                "required": ["value", "from", "to"]
            }),
            &[
                "convert 5 miles to kilometres",
                "how many cups in a litre",
                "100 fahrenheit in celsius",
            ],
        ))
    }
}

#[async_trait]
impl Tool for UnitConvert {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let value = number(&args, "value")?;
        let find = |k: &str| -> ToolResult<&'static Unit> {
            let s = arg_str(&args, k)?;
            unit(s).ok_or_else(|| ToolError::InvalidArgs(format!("I don't know the unit `{s}`")))
        };
        let (from, to) = (find("from")?, find("to")?);
        let v = convert(value, from, to).ok_or_else(|| {
            ToolError::Failed(format!(
                "{} measure {} and {} measure {}, so one can't be turned into the other",
                from.3, from.0, to.3, to.0
            ))
        })?;
        let name = |n: &str, u: &Unit| if n == "1" { u.2 } else { u.3 };
        let ((a, _), (b, rounded)) = (nice(value), nice(v));
        let is = if a == "1" { "is" } else { "are" };
        let about = if rounded { "about " } else { "" };
        Ok(ToolOutput {
            summary: format!("{a} {} {is} {about}{b} {}.", name(&a, from), name(&b, to)),
            data: json!({ "value": v }),
            ..ToolOutput::text("")
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Rates {
    /// When the source last changed them, and when it will next (Unix seconds).
    as_of: i64,
    next: i64,
    /// How much one US dollar buys.
    rates: BTreeMap<String, f64>,
}

async fn fetch() -> ToolResult<Rates> {
    let fail = |e: reqwest::Error| {
        ToolError::Failed(match e.is_connect() || e.is_timeout() {
            true => {
                "I need the internet for today's exchange rates, and I couldn't reach it".into()
            }
            false => format!("the exchange rates didn't load: {e}"),
        })
    };
    let v: Value = super::web::client()?
        .get("https://open.er-api.com/v6/latest/USD")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(fail)?
        .json()
        .await
        .map_err(fail)?;
    let rates: BTreeMap<String, f64> =
        serde_json::from_value(v["rates"].clone()).unwrap_or_default();
    if rates.len() < 20 {
        return Err(ToolError::Failed(
            "the exchange rates didn't load properly".into(),
        ));
    }
    Ok(Rates {
        as_of: v["time_last_update_unix"].as_i64().unwrap_or(0),
        next: v["time_next_update_unix"].as_i64().unwrap_or(0),
        rates,
    })
}

pub struct MoneyConvert(ToolSpec);
impl MoneyConvert {
    pub fn new() -> Self {
        let mut s = spec(
            "convert.currency",
            Tier::Benign,
            "Convert an amount of money between currencies at today's mid-market rate.",
            json!({
                "type": "object",
                "properties": {
                    "amount": {"type": "number"},
                    "from": {"type": "string", "description": "currency name or code, e.g. USD"},
                    "to": {"type": "string", "description": "currency name or code, e.g. INR"}
                },
                "required": ["amount", "from", "to"]
            }),
            &[
                "convert 100 dollars to rupees",
                "how much is 50 euros in pounds",
                "dollar to rupee rate",
            ],
        );
        s.timeout_ms = 20_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for MoneyConvert {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let amount = number(&args, "amount")?;
        let code = |k: &str| -> ToolResult<String> {
            let s = arg_str(&args, k)?.trim();
            currency(s)
                .map(str::to_string)
                .or_else(|| (s.len() == 3 && s.is_ascii()).then(|| s.to_uppercase()))
                .ok_or_else(|| ToolError::InvalidArgs(format!("I don't know the currency `{s}`")))
        };
        let (from, to) = (code("from")?, code("to")?);
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would convert {from} to {to}.")));
        }
        let store: JsonStore<Rates> = JsonStore::new(&ctx.data_dir, "rates.json");
        let mut r = store.load().unwrap_or_default();
        let mut old = false;
        if chrono::Utc::now().timestamp() >= r.next || r.rates.is_empty() {
            match fetch().await {
                Ok(new) => {
                    r = new;
                    store.save(&r)?;
                }
                Err(e) if r.rates.is_empty() => return Err(e),
                Err(_) => old = true, // offline: an older rate beats nothing, and it is said
            }
        }
        let rate = |c: &str| {
            r.rates
                .get(c)
                .copied()
                .filter(|x| *x > 0.0)
                .ok_or_else(|| ToolError::Failed(format!("I have no exchange rate for {c}")))
        };
        let v = amount / rate(&from)? * rate(&to)?;
        let day = chrono::DateTime::from_timestamp(r.as_of, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%-d %B").to_string())
            .unwrap_or_default();
        let when = match old {
            true => format!(" at the rate from {day}; I couldn't get a newer one"),
            false => " at today's rate".into(),
        };
        Ok(ToolOutput {
            summary: format!(
                "{} {} is about {} {}{when}.",
                nice(amount).0,
                money_name(&from),
                nice(v).0,
                money_name(&to)
            ),
            data: json!({ "value": v, "rates_from": day, "source": "exchangerate-api.com" }),
            ..ToolOutput::text("")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(d: &std::path::Path) -> ToolCtx {
        ToolCtx {
            data_dir: d.into(),
            fs_read_roots: vec![],
            dry_run: false,
        }
    }

    #[tokio::test]
    #[rustfmt::skip]
    async fn units() {
        for (v, from, to, want) in [
            (5.0, "miles", "km", "5 miles are about 8.05 kilometres."),
            (1.0, "metre", "cm", "1 metre is 100 centimetres."),
            (5.5, "feet", "cm", "5.5 feet are 167.64 centimetres."),
            (100.0, "c", "fahrenheit", "100 degrees Celsius are 212 degrees Fahrenheit."),
            (-40.0, "f", "c", "-40 degrees Fahrenheit are -40 degrees Celsius."),
            (3.0, "weeks", "days", "3 weeks are 21 days."),
            (2.0, "gb", "mb", "2 gigabytes are 2048 megabytes."),
        ] {
            let a = json!({"value": v, "from": from, "to": to});
            let o = UnitConvert::new().call(a, &ctx(".".as_ref())).await;
            assert_eq!(o.unwrap().summary, want);
        }
        let a = json!({"value": 1, "from": "kg", "to": "km"});
        assert!(UnitConvert::new().call(a, &ctx(".".as_ref())).await.is_err());
    }

    #[test]
    fn no_name_means_two_units() {
        let mut all: Vec<String> = UNITS
            .iter()
            .flat_map(|u| [u.2, u.3].into_iter().chain(u.4.iter().copied()))
            .map(str::to_lowercase)
            .collect();
        all.sort();
        for w in all.windows(2) {
            assert_ne!(w[0], w[1]);
        }
    }

    #[tokio::test]
    async fn money_uses_the_saved_table() {
        let d = tempfile::tempdir().unwrap();
        let far = chrono::Utc::now().timestamp() + 86_400;
        let rates = [("USD", 1.0), ("INR", 90.0), ("EUR", 0.9)];
        let r = Rates {
            as_of: far - 86_400,
            next: far,
            rates: rates.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        };
        JsonStore::new(d.path(), "rates.json").save(&r).unwrap();
        let m = MoneyConvert::new();
        let a = json!({"amount": 18, "from": "euros", "to": "₹"});
        assert_eq!(
            m.call(a, &ctx(d.path())).await.unwrap().summary,
            "18 euros is about 1800 rupees at today's rate."
        );
        let a = json!({"amount": 1, "from": "USD", "to": "XYZ"});
        assert!(m.call(a, &ctx(d.path())).await.is_err());
    }
}
