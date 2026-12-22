//! Curated unit conversions and numeral readings.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::text::{fuzzy_score, rank};

/// One conversion row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitConversion {
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Family {
    Length,
    Mass,
    Volume,
    Data,
    DataRate,
    Speed,
    Time,
    Energy,
    Power,
    Pressure,
    Force,
    Frequency,
    Torque,
    Typography,
    Acceleration,
}

#[derive(Debug, Clone)]
struct Unit {
    family: Family,
    display: &'static str,
    factor: f64,
    names: &'static [&'static str],
    to: &'static [&'static str],
    note: Option<&'static str>,
}

#[derive(Debug, Clone)]
struct Scale {
    display: &'static str,
    names: &'static [&'static str],
    short: &'static str,
    to: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ref {
    Unit(usize),
    Temp(usize),
}

struct UnitTable {
    units: Vec<Unit>,
    exact: HashMap<String, Option<Ref>>,
    folded: HashMap<String, Option<Ref>>,
    normalized: HashMap<String, Option<Ref>>,
    by_display: HashMap<String, Ref>,
    ref_by_display: HashMap<(Family, &'static str), Ref>,
    temp_short: HashMap<String, Ref>,
    fuzzy: Vec<(Ref, String)>,
}

const SCALES: [Scale; 3] = [
    Scale {
        display: "°C",
        names: &["c", "celsius", "centigrade"],
        short: "c",
        to: &["K", "°F"],
    },
    Scale {
        display: "°F",
        names: &["f", "fahrenheit"],
        short: "f",
        to: &["°C", "K"],
    },
    Scale {
        display: "K",
        names: &["kelvin"],
        short: "k",
        to: &["°C", "°F"],
    },
];

fn norm_token(token: &str) -> String {
    let lower: String = token
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '\t' | '\n' | '°' | 'º' | '·'))
        .collect();
    let mut rest = lower.as_str();
    if let Some(stripped) = rest.strip_prefix("deg") {
        rest = if let Some(tail) = stripped.strip_prefix("rees") {
            tail
        } else if let Some(tail) = stripped.strip_prefix("ree") {
            tail
        } else {
            stripped
        };
    }
    rest.to_string()
}

fn add_key(map: &mut HashMap<String, Option<Ref>>, key: String, reference: Ref) {
    if key.is_empty() {
        return;
    }
    match map.get(&key) {
        None => {
            map.insert(key, Some(reference));
        }
        Some(Some(current)) if *current != reference => {
            map.insert(key, None);
        }
        _ => {}
    }
}

fn register(table: &mut UnitTable, reference: Ref, name: &str) {
    add_key(&mut table.exact, name.to_string(), reference);
    add_key(&mut table.folded, name.to_lowercase(), reference);
    let norm = norm_token(name);
    add_key(&mut table.normalized, norm.clone(), reference);
    if norm.chars().count() >= 3
        && !norm
            .chars()
            .any(|ch| ch.is_ascii_digit() || ch == '²' || ch == '³')
    {
        table.fuzzy.push((reference, norm));
    }
}

fn unit_defs() -> Vec<Unit> {
    use Family::*;
    let mut out = Vec::new();
    let mut add = |family: Family,
                   display: &'static str,
                   factor: f64,
                   names: &'static [&'static str],
                   to: &'static [&'static str],
                   note: Option<&'static str>| {
        out.push(Unit {
            family,
            display,
            factor,
            names,
            to,
            note,
        });
    };
    add(
        Length,
        "mm",
        0.001,
        &["mm", "millimetre", "millimeter"],
        &["cm", "in"],
        None,
    );
    add(
        Length,
        "cm",
        0.01,
        &["cm", "centimetre", "centimeter"],
        &["mm", "in"],
        None,
    );
    add(
        Length,
        "m",
        1.0,
        &["m", "metre", "meter"],
        &["cm", "ft"],
        None,
    );
    add(
        Length,
        "km",
        1000.0,
        &["km", "kilometre", "kilometer"],
        &["m", "mi"],
        None,
    );
    add(
        Length,
        "in",
        0.0254,
        &["in", "inch", "inches"],
        &["cm", "mm"],
        None,
    );
    add(
        Length,
        "ft",
        0.3048,
        &["ft", "foot", "feet"],
        &["m", "in"],
        None,
    );
    add(Length, "yd", 0.9144, &["yd", "yard"], &["m", "ft"], None);
    add(Length, "mi", 1609.344, &["mi", "mile"], &["km", "m"], None);
    add(
        Length,
        "nmi",
        1852.0,
        &["nmi", "nauticalmile"],
        &["km", "mi"],
        None,
    );
    add(
        Length,
        "µm",
        1e-6,
        &["µm", "um", "micrometre", "micrometer", "micron"],
        &["mm", "in"],
        None,
    );
    add(
        Length,
        "nm",
        1e-9,
        &["nm", "nanometre", "nanometer"],
        &["µm", "mm"],
        None,
    );
    add(
        Length,
        "au",
        149_597_870_700.0,
        &["au", "astronomicalunit"],
        &["km", "mi"],
        None,
    );
    add(
        Length,
        "ly",
        9_460_730_472_580_800.0,
        &["ly", "lightyear"],
        &["km", "au"],
        None,
    );

    add(
        Mass,
        "mg",
        1e-6,
        &["mg", "milligramme", "milligram"],
        &["g", "oz"],
        None,
    );
    add(
        Mass,
        "g",
        0.001,
        &["g", "gramme", "gram"],
        &["mg", "oz"],
        None,
    );
    add(
        Mass,
        "kg",
        1.0,
        &["kg", "kilogramme", "kilogram"],
        &["g", "lb"],
        None,
    );
    add(
        Mass,
        "t",
        1000.0,
        &["t", "tonne", "metricton"],
        &["kg", "lb"],
        None,
    );
    add(Mass, "lb", 0.45359237, &["lb", "pound"], &["kg", "g"], None);
    add(
        Mass,
        "oz",
        0.028349523125,
        &["oz", "ounce"],
        &["g", "lb"],
        None,
    );
    add(
        Mass,
        "st",
        6.35029318,
        &["st", "stone"],
        &["kg", "lb"],
        None,
    );
    add(
        Mass,
        "ton",
        907.18474,
        &["ton", "shortton", "uston"],
        &["kg", "lb"],
        Some("US customary (2000 lb)"),
    );
    add(
        Mass,
        "long ton",
        1016.0469088,
        &["longton", "imperialton"],
        &["kg", "lb"],
        Some("imperial (2240 lb)"),
    );
    add(
        Mass,
        "µg",
        1e-9,
        &["µg", "ug", "microgramme", "microgram"],
        &["mg", "g"],
        None,
    );
    add(Mass, "ct", 0.0002, &["ct", "carat"], &["g", "mg"], None);
    add(
        Mass,
        "gr",
        0.00006479891,
        &["gr", "grain"],
        &["mg", "g"],
        None,
    );
    add(
        Mass,
        "slug",
        (0.45359237 * 9.80665) / 0.3048,
        &["slug"],
        &["kg", "lb"],
        None,
    );

    add(
        Volume,
        "mL",
        0.001,
        &["ml", "millilitre", "milliliter"],
        &["L", "fl oz"],
        None,
    );
    add(
        Volume,
        "L",
        1.0,
        &["l", "litre", "liter"],
        &["mL", "gal"],
        None,
    );
    add(
        Volume,
        "tsp",
        0.005,
        &["tsp", "teaspoon"],
        &["mL", "US tsp"],
        Some("metric (Canadian)"),
    );
    add(
        Volume,
        "tbsp",
        0.015,
        &["tbsp", "tablespoon"],
        &["mL", "US tbsp"],
        Some("metric (Canadian)"),
    );
    add(
        Volume,
        "cup",
        0.25,
        &["cup"],
        &["mL", "US cup"],
        Some("metric (Canadian)"),
    );
    add(
        Volume,
        "US tsp",
        0.00492892159375,
        &["us tsp", "us teaspoon"],
        &["mL", "tsp"],
        Some("US customary"),
    );
    add(
        Volume,
        "US tbsp",
        0.01478676478125,
        &["us tbsp", "us tablespoon"],
        &["mL", "tbsp"],
        Some("US customary"),
    );
    add(
        Volume,
        "US cup",
        0.2365882365,
        &["us cup"],
        &["mL", "cup"],
        Some("US customary"),
    );
    add(
        Volume,
        "fl oz",
        0.0295735295625,
        &["fl oz", "fluidounce", "us fl oz"],
        &["mL", "tbsp"],
        Some("US customary"),
    );
    add(
        Volume,
        "pint",
        0.473176473,
        &["pint", "pt", "us pint"],
        &["mL", "cup"],
        Some("US customary"),
    );
    add(
        Volume,
        "qt",
        0.946352946,
        &["qt", "quart", "us qt", "us quart"],
        &["L", "cup"],
        Some("US customary"),
    );
    add(
        Volume,
        "gal",
        3.785411784,
        &["gal", "gallon", "us gal", "us gallon"],
        &["L", "pint"],
        Some("US customary"),
    );
    add(
        Volume,
        "stick",
        0.11829411825,
        &["stick"],
        &["US cup", "mL"],
        Some("US customary (1/2 US cup)"),
    );
    add(
        Volume,
        "imp gal",
        4.54609,
        &["imp gal", "imperial gallon", "imp gallon"],
        &["L", "gal"],
        Some("imperial"),
    );
    add(
        Volume,
        "imp pint",
        0.56826125,
        &["imp pint", "imperial pint"],
        &["mL", "pint"],
        Some("imperial"),
    );
    add(
        Volume,
        "imp fl oz",
        0.0284130625,
        &["imp fl oz", "imperial fluid ounce", "imp fluid ounce"],
        &["mL", "fl oz"],
        Some("imperial"),
    );

    add(Data, "bit", 0.125, &["bit", "b"], &["B"], None);
    add(
        Data,
        "kbit",
        125.0,
        &["kbit", "kilobit"],
        &["kB", "bit"],
        None,
    );
    add(
        Data,
        "Mbit",
        125_000.0,
        &["mbit", "megabit"],
        &["MB", "kbit"],
        None,
    );
    add(
        Data,
        "Gbit",
        125_000_000.0,
        &["gbit", "gigabit"],
        &["MB", "Mbit"],
        None,
    );
    add(Data, "B", 1.0, &["B", "byte"], &["KB", "KiB"], None);
    add(
        Data,
        "KB",
        1000.0,
        &["KB", "kilobyte"],
        &["MB", "KiB"],
        None,
    );
    add(Data, "MB", 1e6, &["MB", "megabyte"], &["GB", "MiB"], None);
    add(Data, "GB", 1e9, &["GB", "gigabyte"], &["TB", "GiB"], None);
    add(Data, "TB", 1e12, &["TB", "terabyte"], &["GB", "TiB"], None);
    add(Data, "PB", 1e15, &["PB", "petabyte"], &["TB", "PiB"], None);
    add(
        Data,
        "KiB",
        1024.0,
        &["KiB", "kibibyte"],
        &["kB", "B"],
        None,
    );
    add(
        Data,
        "MiB",
        1_048_576.0,
        &["MiB", "mebibyte"],
        &["MB", "KiB"],
        None,
    );
    add(
        Data,
        "GiB",
        1_073_741_824.0,
        &["GiB", "gibibyte"],
        &["GB", "MiB"],
        None,
    );
    add(
        Data,
        "TiB",
        1_099_511_627_776.0,
        &["TiB", "tebibyte"],
        &["TB", "GiB"],
        None,
    );
    add(
        Data,
        "PiB",
        1_125_899_906_842_624.0,
        &["PiB", "pebibyte"],
        &["PB", "TiB"],
        None,
    );

    add(DataRate, "bit/s", 0.125, &["bit/s", "bps"], &["B/s"], None);
    add(
        DataRate,
        "kbit/s",
        125.0,
        &["kbit/s", "kbps"],
        &["kB/s"],
        None,
    );
    add(
        DataRate,
        "Mbit/s",
        125_000.0,
        &["Mbit/s", "Mbps"],
        &["MB/s", "Gbit/s"],
        None,
    );
    add(
        DataRate,
        "Gbit/s",
        125_000_000.0,
        &["Gbit/s", "Gbps"],
        &["MB/s", "GB/s"],
        None,
    );
    add(
        DataRate,
        "B/s",
        1.0,
        &["B/s", "byte/s", "Bps"],
        &["bit/s", "kB/s"],
        None,
    );
    add(
        DataRate,
        "kB/s",
        1000.0,
        &["kB/s", "kilobyte/s"],
        &["kbit/s", "MB/s"],
        None,
    );
    add(
        DataRate,
        "MB/s",
        1e6,
        &["MB/s", "MBps"],
        &["Mbit/s", "GB/s"],
        None,
    );
    add(
        DataRate,
        "GB/s",
        1e9,
        &["GB/s", "GBps"],
        &["MB/s", "Gbit/s"],
        None,
    );
    add(
        DataRate,
        "TB/s",
        1e12,
        &["TB/s", "TBps"],
        &["GB/s", "Gbit/s"],
        None,
    );

    add(
        Speed,
        "m/s",
        1.0,
        &["m/s", "metre/s", "meter/s"],
        &["km/h", "mph"],
        None,
    );
    add(
        Speed,
        "km/h",
        1000.0 / 3600.0,
        &[
            "km/h",
            "kmh",
            "kmph",
            "kph",
            "km/hr",
            "kilometre/h",
            "kilometer/h",
        ],
        &["m/s", "mph"],
        None,
    );
    add(
        Speed,
        "mph",
        1609.344 / 3600.0,
        &["mph", "mi/hr", "mile/h", "miles/h"],
        &["km/h", "m/s"],
        None,
    );
    add(
        Speed,
        "kn",
        1852.0 / 3600.0,
        &["kn", "knot"],
        &["km/h", "mph"],
        None,
    );
    add(
        Speed,
        "ft/s",
        0.3048,
        &["ft/s", "foot/s", "feet/s"],
        &["m/s", "km/h"],
        None,
    );

    add(Time, "ns", 1e-9, &["ns", "nanosecond"], &["µs", "ms"], None);
    add(
        Time,
        "µs",
        1e-6,
        &["µs", "us", "microsecond"],
        &["ms", "s"],
        None,
    );
    add(Time, "ms", 0.001, &["ms", "millisecond"], &["s"], None);
    add(Time, "s", 1.0, &["s", "sec", "second"], &["min", "h"], None);
    add(Time, "min", 60.0, &["min", "minute"], &["h", "s"], None);
    add(Time, "h", 3600.0, &["h", "hr", "hour"], &["min", "d"], None);
    add(Time, "d", 86_400.0, &["d", "day"], &["h", "wk"], None);
    add(Time, "wk", 604_800.0, &["wk", "week"], &["d", "h"], None);
    add(
        Time,
        "fortnight",
        1_209_600.0,
        &["fortnight"],
        &["d", "wk"],
        None,
    );
    add(
        Time,
        "yr",
        31_557_600.0,
        &["yr", "year", "julianyear"],
        &["d", "wk"],
        Some("Julian year (365.25 d)"),
    );
    add(
        Time,
        "decade",
        315_576_000.0,
        &["decade"],
        &["yr", "d"],
        None,
    );
    add(
        Time,
        "century",
        3_155_760_000.0,
        &["century"],
        &["decade", "yr"],
        None,
    );

    add(Energy, "J", 1.0, &["j", "joule"], &["kJ", "cal"], None);
    add(
        Energy,
        "kJ",
        1000.0,
        &["kj", "kilojoule"],
        &["J", "kcal"],
        None,
    );
    add(
        Energy,
        "MJ",
        1e6,
        &["mj", "megajoule"],
        &["kJ", "kWh"],
        None,
    );
    add(
        Energy,
        "cal",
        4.184,
        &["cal", "calorie"],
        &["J", "kJ"],
        Some("thermochemical (4.184 J)"),
    );
    add(
        Energy,
        "kcal",
        4184.0,
        &["kcal", "kilocalorie", "foodcalorie"],
        &["kJ", "cal"],
        Some("thermochemical (4184 J)"),
    );
    add(
        Energy,
        "Wh",
        3600.0,
        &["wh", "watthour"],
        &["J", "kWh"],
        None,
    );
    add(
        Energy,
        "kWh",
        3.6e6,
        &["kwh", "kilowatthour"],
        &["MJ", "kcal"],
        None,
    );
    add(
        Energy,
        "BTU",
        1055.05585262,
        &["btu", "britishthermalunit"],
        &["J", "kJ"],
        Some("IT (1055.05585262 J)"),
    );
    add(
        Energy,
        "therm",
        105_505_585.262,
        &["therm"],
        &["kWh", "MJ"],
        Some("IT (100 000 BTU)"),
    );
    add(
        Energy,
        "eV",
        1.602176634e-19,
        &["ev", "electronvolt"],
        &["J"],
        None,
    );

    add(Power, "W", 1.0, &["w", "watt"], &["kW", "hp"], None);
    add(Power, "kW", 1000.0, &["kw", "kilowatt"], &["W", "hp"], None);
    add(Power, "MW", 1e6, &["mw", "megawatt"], &["kW", "hp"], None);
    add(
        Power,
        "hp",
        550.0 * 0.3048 * 0.45359237 * 9.80665,
        &["hp", "horsepower", "mechanicalhorsepower"],
        &["kW", "W"],
        Some("mechanical (550 ft·lbf/s)"),
    );
    add(
        Power,
        "PS",
        735.49875,
        &["ps", "metrichorsepower"],
        &["kW", "hp"],
        Some("metric (75 kgf·m/s)"),
    );
    add(
        Power,
        "BTU/h",
        0.2930710701722222,
        &["btu/h", "btuh"],
        &["W", "kW"],
        None,
    );

    add(
        Pressure,
        "Pa",
        1.0,
        &["pa", "pascal"],
        &["kPa", "psi"],
        None,
    );
    add(
        Pressure,
        "hPa",
        100.0,
        &["hpa", "hectopascal"],
        &["Pa", "mmHg"],
        None,
    );
    add(
        Pressure,
        "kPa",
        1000.0,
        &["kpa", "kilopascal"],
        &["Pa", "psi"],
        None,
    );
    add(
        Pressure,
        "MPa",
        1e6,
        &["mpa", "megapascal"],
        &["bar", "psi"],
        None,
    );
    add(Pressure, "bar", 1e5, &["bar"], &["psi", "kPa"], None);
    add(
        Pressure,
        "mbar",
        100.0,
        &["mbar", "millibar"],
        &["hPa", "Pa"],
        None,
    );
    add(
        Pressure,
        "atm",
        101_325.0,
        &["atm", "atmosphere"],
        &["kPa", "psi"],
        None,
    );
    add(
        Pressure,
        "psi",
        (0.45359237 * 9.80665) / (0.0254_f64 * 0.0254),
        &["psi", "poundpersquareinch"],
        &["bar", "kPa"],
        None,
    );
    add(
        Pressure,
        "torr",
        101_325.0 / 760.0,
        &["torr"],
        &["Pa", "mmHg"],
        None,
    );
    add(
        Pressure,
        "mmHg",
        133.322387415,
        &["mmhg", "millimetreofmercury", "millimeterofmercury"],
        &["Pa", "torr"],
        Some("conventional (133.322387415 Pa)"),
    );
    add(
        Pressure,
        "inHg",
        3386.388640341,
        &["inhg", "inchofmercury"],
        &["kPa", "hPa"],
        None,
    );

    add(Force, "N", 1.0, &["n", "newton"], &["lbf", "kgf"], None);
    add(Force, "kN", 1000.0, &["kilonewton"], &["N", "lbf"], None);
    add(Force, "dyn", 1e-5, &["dyn", "dyne"], &["N", "lbf"], None);
    add(
        Force,
        "lbf",
        0.45359237 * 9.80665,
        &["lbf", "poundforce"],
        &["N", "kgf"],
        None,
    );
    add(
        Force,
        "kgf",
        9.80665,
        &["kgf", "kilogramforce", "kilopond"],
        &["N", "lbf"],
        None,
    );

    add(
        Frequency,
        "Hz",
        1.0,
        &["hz", "hertz"],
        &["kHz", "rpm"],
        None,
    );
    add(
        Frequency,
        "kHz",
        1000.0,
        &["khz", "kilohertz"],
        &["Hz", "MHz"],
        None,
    );
    add(
        Frequency,
        "MHz",
        1e6,
        &["mhz", "megahertz"],
        &["kHz", "GHz"],
        None,
    );
    add(
        Frequency,
        "GHz",
        1e9,
        &["ghz", "gigahertz"],
        &["MHz", "Hz"],
        None,
    );
    add(
        Frequency,
        "THz",
        1e12,
        &["thz", "terahertz"],
        &["GHz", "MHz"],
        None,
    );
    add(
        Frequency,
        "rpm",
        1.0 / 60.0,
        &["rpm", "revolutionsperminute"],
        &["Hz", "kHz"],
        None,
    );

    add(
        Torque,
        "N·m",
        1.0,
        &["newtonmetre", "newtonmeter", "n·m"],
        &["ft·lb", "in·lb"],
        None,
    );
    add(
        Torque,
        "ft·lb",
        0.3048 * 0.45359237 * 9.80665,
        &["ftlb", "ft·lb", "lbft", "lbf·ft", "footpound"],
        &["N·m", "in·lb"],
        None,
    );
    add(
        Torque,
        "in·lb",
        (0.3048 * 0.45359237 * 9.80665) / 12.0,
        &["inlb", "in·lb", "inchpound"],
        &["N·m", "ft·lb"],
        None,
    );
    add(
        Torque,
        "kgf·m",
        9.80665,
        &["kgfm", "kgf·m", "kilogramforcemetre"],
        &["N·m", "ft·lb"],
        None,
    );

    add(Typography, "px", 1.0, &["px", "pixel"], &["pt", "pc"], None);
    add(
        Typography,
        "pt",
        4.0 / 3.0,
        &["point", "typographicpoint"],
        &["px", "pc"],
        None,
    );
    add(Typography, "pc", 16.0, &["pc", "pica"], &["pt", "px"], None);

    add(
        Acceleration,
        "m/s²",
        1.0,
        &["m/s2", "m/s²", "metre/s2", "meter/s2", "metrepersecond2"],
        &["ft/s²", "g"],
        None,
    );
    add(
        Acceleration,
        "ft/s²",
        0.3048,
        &["ft/s2", "ft/s²", "foot/s2"],
        &["m/s²", "g"],
        None,
    );
    add(
        Acceleration,
        "g",
        9.80665,
        &["gee", "gforce", "gravity", "standardgravity"],
        &["m/s²", "ft/s²"],
        Some("standard gravity (9.80665 m/s²)"),
    );
    out
}

fn table() -> &'static UnitTable {
    static TABLE: OnceLock<UnitTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let units = unit_defs();
        let mut table = UnitTable {
            units: Vec::new(),
            exact: HashMap::new(),
            folded: HashMap::new(),
            normalized: HashMap::new(),
            by_display: HashMap::new(),
            ref_by_display: HashMap::new(),
            temp_short: HashMap::new(),
            fuzzy: Vec::new(),
        };
        for (index, unit) in units.into_iter().enumerate() {
            if !table.by_display.contains_key(unit.display) {
                table
                    .by_display
                    .insert(unit.display.to_string(), Ref::Unit(index));
            }
            table
                .ref_by_display
                .insert((unit.family, unit.display), Ref::Unit(index));
            for name in unit.names {
                register(&mut table, Ref::Unit(index), name);
            }
            table.units.push(unit);
        }
        for (index, scale) in SCALES.iter().enumerate() {
            let reference = Ref::Temp(index);
            table
                .by_display
                .insert(scale.display.to_string(), reference);
            table.temp_short.insert(norm_token(scale.short), reference);
            for name in scale.names {
                register(&mut table, reference, name);
            }
        }
        table
    })
}

fn lookup(token: &str) -> Option<Ref> {
    let table = table();
    if let Some(found) = table.exact.get(token) {
        return *found;
    }
    if let Some(found) = table.folded.get(&token.to_lowercase()) {
        return *found;
    }
    if let Some(found) = table.normalized.get(&norm_token(token)) {
        return *found;
    }
    None
}

fn fuzzy_unit(token: &str) -> Option<(Ref, String, bool)> {
    let norm = norm_token(token);
    if norm.chars().count() < 3 {
        return None;
    }
    let table = table();
    let ranked = rank(&table.fuzzy, |(_reference, name)| fuzzy_score(&norm, name));
    let (_, best_score) = ranked.first().copied()?;
    if best_score < 120.0 {
        return None;
    }
    let top: Vec<(Ref, String)> = ranked
        .iter()
        .filter(|(_, score)| *score == best_score)
        .map(|(index, _)| table.fuzzy[*index].clone())
        .collect();
    let shortest = top
        .iter()
        .map(|(_, name)| name.chars().count())
        .min()
        .unwrap_or(0);
    let tight: Vec<(Ref, String)> = top
        .into_iter()
        .filter(|(_, name)| name.chars().count() == shortest)
        .collect();
    let first = tight.first()?;
    if !tight.iter().all(|(reference, _)| *reference == first.0) {
        return None;
    }
    let prefix = first.1.starts_with(&norm);
    Some((first.0, first.1.clone(), prefix))
}

#[derive(Debug, Clone, Copy)]
struct Spelling {
    reference: Option<Ref>,
    known: bool,
    prefix: bool,
}

fn resolve_spelling(token: &str) -> Spelling {
    let t = token.trim();
    if let Some(reference) = lookup(t) {
        return Spelling {
            reference: Some(reference),
            known: true,
            prefix: true,
        };
    }
    if t.chars().count() > 2 && (t.to_lowercase().ends_with('s')) {
        let singular = &t[..t.len() - 1];
        if let Some(reference) = lookup(singular) {
            return Spelling {
                reference: Some(reference),
                known: true,
                prefix: true,
            };
        }
    }
    match fuzzy_unit(t) {
        Some((reference, _name, prefix)) => Spelling {
            reference: Some(reference),
            known: false,
            prefix,
        },
        None => Spelling {
            reference: None,
            known: false,
            prefix: false,
        },
    }
}

fn resolve_unit(token: &str) -> Option<Ref> {
    resolve_spelling(token).reference
}

fn degree_marked(token: &str) -> bool {
    token.contains('°') || token.contains('º') || token.to_lowercase().contains("deg")
}

fn resolve_scale_short(token: &str, require_marker: bool) -> Option<Ref> {
    if require_marker && !degree_marked(token) {
        return None;
    }
    table().temp_short.get(&norm_token(token)).copied()
}

fn resolve_context(token: &str, reference: Ref, require: Option<Family>) -> Option<Ref> {
    let require = require?;
    let Ref::Unit(index) = reference else {
        return None;
    };
    let unit = &table().units[index];
    (unit.family == require && norm_token(token) == norm_token(unit.display)).then_some(reference)
}

fn resolve_contexts(token: &str, require: Option<Family>) -> Option<Ref> {
    let table = table();
    let spellings = [
        (Family::Acceleration, "g"),
        (Family::Typography, "pt"),
        (Family::Torque, "N·m"),
        (Family::Force, "kN"),
    ];
    for (family, display) in spellings {
        if let Some(reference) = table.ref_by_display.get(&(family, display))
            && let Some(found) = resolve_context(token, *reference, require)
        {
            return Some(found);
        }
    }
    None
}

/// Format a number like the launcher rows: integers exact, otherwise six
/// significant digits with a float tail removed, or exponential beyond the
/// normal range.
pub fn fmt_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
        return format!("{}", value as i64);
    }
    let abs = value.abs();
    if abs != 0.0 && !(1e-6..1e15).contains(&abs) {
        let text = format!("{:.4e}", value);
        if let Some((mantissa, exponent)) = text.split_once('e') {
            let exp: i32 = exponent.parse().unwrap_or(0);
            return format!("{mantissa}e{}{}", if exp >= 0 { "+" } else { "" }, exp);
        }
        return text;
    }
    let exponent = abs.log10().floor() as i32;
    let decimals = (5 - exponent).max(0) as usize;
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        text = "0".to_string();
    }
    text
}

/// Whether `text` parses as a conversion amount.
pub fn is_amount(text: &str) -> bool {
    parse_amount(text).is_some()
}

fn parse_amount(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if t.contains('/') {
        let sign = if t.starts_with('-') { -1.0 } else { 1.0 };
        let unsigned = t.trim_start_matches(['+', '-']);
        let (whole_part, fraction) = match unsigned.split_once(' ') {
            Some((whole, fraction)) => (Some(whole.trim()), fraction.trim()),
            None => (None, unsigned),
        };
        let (num, den) = fraction.split_once('/')?;
        let numerator: f64 = num.trim().parse().ok()?;
        let denominator: f64 = den.trim().parse().ok()?;
        if denominator == 0.0 {
            return None;
        }
        let whole: f64 = match whole_part {
            Some(part) if !part.is_empty() => part.parse().ok()?,
            _ => 0.0,
        };
        return Some(sign * (whole + numerator / denominator));
    }
    if t.contains(',') {
        let unsigned = t.trim_start_matches(['+', '-']);
        let mut parts = unsigned.split('.');
        let integer = parts.next().unwrap_or("");
        let fraction = parts.next();
        let groups: Vec<&str> = integer.split(',').collect();
        if groups.is_empty()
            || groups[0].len() > 3
            || groups[0].is_empty()
            || groups[1..].iter().any(|group| group.len() != 3)
        {
            return None;
        }
        let _ = fraction;
        let flat = t.replace(',', "");
        return flat.parse::<f64>().ok().filter(|value| value.is_finite());
    }
    t.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn split_amount_unit(text: &str) -> Option<(String, String)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut whitespace: Vec<usize> = trimmed
        .char_indices()
        .filter(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| index)
        .collect();
    whitespace.reverse();
    for index in whitespace {
        let left = trimmed[..index].trim();
        let right = trimmed[index..].trim();
        if !left.is_empty() && !right.is_empty() && parse_amount(left).is_some() {
            return Some((left.to_string(), right.to_string()));
        }
    }
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    for split in (1..chars.len()).rev() {
        let index = chars[split].0;
        let left = &trimmed[..index];
        let right = &trimmed[index..];
        if parse_amount(left).is_some()
            && !right.is_empty()
            && !right
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
        {
            return Some((left.to_string(), right.to_string()));
        }
    }
    None
}

#[derive(Debug, Clone)]
struct Parsed {
    amount_text: String,
    from_token: String,
    to_token: Option<String>,
}

fn separator_positions(s: &str) -> Vec<(usize, usize, String)> {
    let words: Vec<(usize, &str)> = s.match_indices(|ch: char| ch.is_whitespace()).collect();
    let _ = words;
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        while start < bytes.len() && bytes[start].is_ascii_whitespace() {
            start += 1;
        }
        let mut end = start;
        while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
            end += 1;
        }
        if start < end {
            let word = s[start..end].to_lowercase();
            if matches!(word.as_str(), "to" | "into" | "in" | "as" | "=" | "->") {
                out.push((start, end, word));
            }
        }
        start = end;
    }
    out
}

fn parse_query(s: &str) -> Option<Parsed> {
    for (start, end, _word) in separator_positions(s) {
        let left = s[..start].trim();
        let right = s[end..].trim();
        if right.is_empty() {
            continue;
        }
        if let Some((amount_text, from_token)) = split_amount_unit(left) {
            return Some(Parsed {
                amount_text,
                from_token,
                to_token: Some(right.to_string()),
            });
        }
    }
    let (amount_text, from_token) = split_amount_unit(s)?;
    Some(Parsed {
        amount_text,
        from_token,
        to_token: None,
    })
}

const ROMAN_VALUES: [(i64, &str); 13] = [
    (1000, "M"),
    (900, "CM"),
    (500, "D"),
    (400, "CD"),
    (100, "C"),
    (90, "XC"),
    (50, "L"),
    (40, "XL"),
    (10, "X"),
    (9, "IX"),
    (5, "V"),
    (4, "IV"),
    (1, "I"),
];

fn to_roman(n: i64) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut rest = n;
    let mut out = String::new();
    for (value, glyph) in ROMAN_VALUES {
        while rest >= value {
            out.push_str(glyph);
            rest -= value;
        }
    }
    Some(out)
}

fn from_roman(s: &str) -> Option<i64> {
    let value_of = |ch: char| -> Option<i64> {
        match ch {
            'I' => Some(1),
            'V' => Some(5),
            'X' => Some(10),
            'L' => Some(50),
            'C' => Some(100),
            'D' => Some(500),
            'M' => Some(1000),
            _ => None,
        }
    };
    let chars: Vec<char> = s.chars().collect();
    let mut total = 0i64;
    for (index, ch) in chars.iter().enumerate() {
        let value = value_of(*ch)?;
        let next = chars
            .get(index + 1)
            .and_then(|ch| value_of(*ch))
            .unwrap_or(0);
        total += if value < next { -value } else { value };
    }
    (to_roman(total).as_deref() == Some(s)).then_some(total)
}

fn numeral_base(word: &str) -> Option<&'static str> {
    match norm_token(word).as_str() {
        "hex" | "hexadecimal" | "base16" => Some("hex"),
        "bin" | "binary" | "base2" => Some("bin"),
        "oct" | "octal" | "base8" => Some("oct"),
        "dec" | "decimal" | "base10" | "arabic" => Some("dec"),
        "roman" | "romannumeral" => Some("roman"),
        _ => None,
    }
}

fn numeral_repr(value: i64, base: &str) -> Option<String> {
    match base {
        "dec" => Some(value.to_string()),
        "hex" => Some(format!("0x{value:x}")),
        "oct" => Some(format!("0o{value:o}")),
        "bin" => Some(format!("0b{value:b}")),
        "roman" => to_roman(value),
        _ => None,
    }
}

fn numeral_row(value: i64, wanted: &str) -> Vec<UnitConversion> {
    let Some(title) = numeral_repr(value, wanted) else {
        return Vec::new();
    };
    let others: Vec<String> = ["dec", "hex", "bin", "roman"]
        .iter()
        .filter(|base| **base != wanted)
        .filter_map(|base| numeral_repr(value, base))
        .collect();
    vec![UnitConversion {
        title,
        description: Some(others.join("  ·  ")),
    }]
}

fn char_for(value: i64) -> Option<String> {
    if !(33..=0x10ffff).contains(&value) || (0xd800..=0xdfff).contains(&value) {
        return None;
    }
    char::from_u32(value as u32).map(|ch| ch.to_string())
}

fn parse_literal(literal: &str) -> Option<i64> {
    if !literal.is_ascii() {
        return None;
    }
    let prefix = literal.get(..2)?.to_ascii_lowercase();
    let rest = &literal[2..];
    let radix = match prefix.as_str() {
        "0x" => 16,
        "0b" => 2,
        "0o" => 8,
        _ => return None,
    };
    i64::from_str_radix(rest, radix).ok()
}

fn split_once_sep(s: &str) -> Option<(&str, &str)> {
    for (start, end, _) in separator_positions(s) {
        let left = s[..start].trim();
        let right = s[end..].trim();
        if !left.is_empty() && !right.is_empty() {
            return Some((left, right));
        }
    }
    None
}

fn is_literal_shape(text: &str) -> bool {
    if text.len() < 3 || !text.is_ascii() {
        return false;
    }
    matches!(&text[..2].to_ascii_lowercase()[..], "0x" | "0b" | "0o")
        && text[2..].chars().all(|ch| ch.is_ascii_alphanumeric())
}

fn numeral_conversions(s: &str) -> Option<Vec<UnitConversion>> {
    if let Some((left, target)) = split_once_sep(s) {
        let head = left.trim();
        if is_literal_shape(head) {
            let value = parse_literal(head)?;
            let wanted = numeral_base(target)?;
            return Some(numeral_row(value, wanted));
        }
        if !head.is_empty() && head.len() <= 15 && head.chars().all(|ch| "IVXLCDM".contains(ch)) {
            let value = from_roman(head)?;
            let wanted = numeral_base(target)?;
            return Some(numeral_row(value, wanted));
        }
        if !head.is_empty() && head.chars().all(|ch| ch.is_ascii_digit()) {
            let value: i64 = head.parse().ok()?;
            if matches!(
                norm_token(target).as_str(),
                "char" | "character" | "ascii" | "unicode" | "codepoint"
            ) {
                let ch = char_for(value)?;
                let reps: Vec<String> = ["dec", "hex", "bin", "roman"]
                    .iter()
                    .filter_map(|base| numeral_repr(value, base))
                    .collect();
                return Some(vec![UnitConversion {
                    title: ch,
                    description: Some(reps.join("  ·  ")),
                }]);
            }
            let wanted = numeral_base(target)?;
            return Some(numeral_row(value, wanted));
        }
        return None;
    }
    if is_literal_shape(s) {
        let value = parse_literal(s)?;
        let bases = match s.as_bytes()[1].to_ascii_lowercase() {
            b'x' => ["dec", "bin"],
            b'b' => ["dec", "hex"],
            b'o' => ["dec", "hex"],
            _ => return None,
        };
        return Some(
            bases
                .into_iter()
                .flat_map(|base| numeral_row(value, base))
                .collect(),
        );
    }
    if !s.is_empty() && s.len() <= 15 && s.chars().all(|ch| "IVXLCDM".contains(ch)) {
        let value = from_roman(s)?;
        return Some(
            ["dec", "hex"]
                .into_iter()
                .flat_map(|base| numeral_row(value, base))
                .collect(),
        );
    }
    None
}

fn by_display(display: &str) -> Option<Ref> {
    table().by_display.get(display).copied()
}

fn pick_rate_unit(names: &'static [&'static str], bytes_per_second: f64) -> &'static str {
    let mut chosen = names[0];
    for name in names {
        if let Some(Ref::Unit(index)) = by_display(name)
            && bytes_per_second >= table().units[index].factor
        {
            chosen = name;
        }
    }
    names
        .iter()
        .find(|name| **name == chosen)
        .copied()
        .unwrap_or(names[0])
}

fn rate_conversion(s: &str) -> Option<Vec<UnitConversion>> {
    for (start, end, word) in separator_positions(s) {
        if !matches!(word.as_str(), "in" | "per" | "over" | "/") {
            continue;
        }
        let left = s[..start].trim();
        let right = s[end..].trim();
        if left.is_empty() || right.is_empty() {
            continue;
        }
        let Some((size_text, from_token)) = split_amount_unit(left) else {
            continue;
        };
        let Some((span_text, time_token)) = split_amount_unit(right) else {
            continue;
        };
        let Some(Ref::Unit(from_index)) = resolve_unit(&from_token) else {
            continue;
        };
        let Some(Ref::Unit(time_index)) = resolve_unit(&time_token) else {
            continue;
        };
        let from = table().units[from_index].clone();
        let time = table().units[time_index].clone();
        if from.family != Family::Data || time.family != Family::Time {
            continue;
        }
        let size = parse_amount(&size_text)?;
        let span = parse_amount(&span_text)?;
        if span <= 0.0 {
            return None;
        }
        let bytes_per_second = (size * from.factor) / (span * time.factor);
        let side_bit = from.display.ends_with("bit");
        let names: &'static [&'static str] = if side_bit {
            &["bit/s", "kbit/s", "Mbit/s", "Gbit/s"]
        } else {
            &["B/s", "kB/s", "MB/s", "GB/s", "TB/s"]
        };
        let unit = pick_rate_unit(names, bytes_per_second);
        let other = if side_bit {
            unit.replace("bit/s", "B/s")
        } else {
            unit.replace("B/s", "bit/s")
        };
        let factor_of = |name: &str| -> f64 {
            match by_display(name) {
                Some(Ref::Unit(index)) => table().units[index].factor,
                _ => 1.0,
            }
        };
        return Some(vec![UnitConversion {
            title: format!(
                "{size_text} {} in {span_text} {} = {} {unit}",
                from.display,
                time.display,
                fmt_number(bytes_per_second / factor_of(unit))
            ),
            description: Some(format!(
                "= {} {other}",
                fmt_number(bytes_per_second / factor_of(&other))
            )),
        }]);
    }
    None
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a
}

fn aspect_ratio(s: &str) -> Option<Vec<UnitConversion>> {
    let mut parts = s.splitn(2, ['x', '×']);
    let width_text = parts.next()?.trim();
    let height_text = parts.next()?.trim();
    if !(3..=5).contains(&width_text.len()) || !(3..=5).contains(&height_text.len()) {
        return None;
    }
    if !width_text.chars().all(|ch| ch.is_ascii_digit())
        || !height_text.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let width: i64 = width_text.parse().ok()?;
    let height: i64 = height_text.parse().ok()?;
    if height == 0 {
        return None;
    }
    let divisor = gcd(width, height);
    let megapixels = {
        let raw = (width * height) as f64 / 1e6;
        let exp = raw.abs().log10().floor() as i32;
        let decimals = (2 - exp).max(0) as usize;
        let text = format!("{raw:.decimals$}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some(vec![UnitConversion {
        title: format!("{}:{}", width / divisor, height / divisor),
        description: Some(format!("{width} × {height}  ·  {megapixels} Mpx")),
    }])
}

struct Ingredient {
    names: &'static [&'static str],
    label: &'static str,
    grams_per_us_cup: f64,
}

const INGREDIENTS: [Ingredient; 10] = [
    Ingredient {
        names: &["water"],
        label: "water",
        grams_per_us_cup: 236.5882365,
    },
    Ingredient {
        names: &["milk"],
        label: "milk",
        grams_per_us_cup: 245.0,
    },
    Ingredient {
        names: &["butter"],
        label: "butter",
        grams_per_us_cup: 226.8,
    },
    Ingredient {
        names: &["flour", "allpurposeflour", "plainflour"],
        label: "all-purpose flour",
        grams_per_us_cup: 125.0,
    },
    Ingredient {
        names: &["sugar", "granulatedsugar", "whitesugar"],
        label: "granulated sugar",
        grams_per_us_cup: 200.0,
    },
    Ingredient {
        names: &["brownsugar"],
        label: "packed brown sugar",
        grams_per_us_cup: 220.0,
    },
    Ingredient {
        names: &["honey"],
        label: "honey",
        grams_per_us_cup: 340.0,
    },
    Ingredient {
        names: &["oil", "vegetableoil"],
        label: "vegetable oil",
        grams_per_us_cup: 218.0,
    },
    Ingredient {
        names: &["rice", "riceuncooked"],
        label: "uncooked rice",
        grams_per_us_cup: 185.0,
    },
    Ingredient {
        names: &["oats", "rolledoats", "oatmeal"],
        label: "rolled oats",
        grams_per_us_cup: 90.0,
    },
];

fn ingredient_conversion(s: &str) -> Option<Vec<UnitConversion>> {
    let (head, target_text) = match split_once_sep(s) {
        Some((head, target)) => (head.trim(), Some(target.trim())),
        None => (s.trim(), None),
    };
    let mut parsed = None;
    for (index, ch) in head.char_indices() {
        if !ch.is_whitespace() {
            continue;
        }
        let amount_candidate = head[..index].trim();
        if parse_amount(amount_candidate).is_none() {
            continue;
        }
        let tail = head[index..].trim();
        let words: Vec<&str> = tail.split_whitespace().collect();
        for count in (1..=3.min(words.len())).rev() {
            let unit_text = words[..count].join(" ");
            if resolve_unit(&unit_text).is_some() {
                let after = words[count..].join(" ");
                if !after.is_empty() {
                    parsed = Some((amount_candidate.to_string(), unit_text, after));
                    break;
                }
            }
        }
        if parsed.is_some() {
            break;
        }
    }
    let (amount_text, from_token, after) = parsed?;
    let Some(Ref::Unit(from_index)) = resolve_unit(&from_token) else {
        return None;
    };
    let from = table().units[from_index].clone();
    if from.family != Family::Volume && from.family != Family::Mass {
        return None;
    }
    let after = after.strip_prefix("of ").unwrap_or(&after).trim();
    if after.is_empty() || after.split_whitespace().count() > 2 {
        return None;
    }
    let ingredient_norm = norm_token(after);
    let ingredient = INGREDIENTS
        .iter()
        .find(|item| item.names.iter().any(|name| *name == ingredient_norm))?;
    let amount = parse_amount(&amount_text)?;
    let density = ingredient.grams_per_us_cup / 236.5882365;
    let millilitres = if from.family == Family::Volume {
        amount * from.factor * 1000.0
    } else {
        (amount * from.factor * 1000.0) / density
    };
    let density_text = {
        let rounded = (density * 10000.0).round() / 10000.0;
        fmt_number(rounded)
    };
    let note = format!("{}, {} g/mL", ingredient.label, density_text);
    let chart = format!("1 US cup = {} g", fmt_number(ingredient.grams_per_us_cup));
    let mass_in = |unit: &Unit| (millilitres * density) / 1000.0 / unit.factor;
    let volume_in = |unit: &Unit| millilitres / 1000.0 / unit.factor;
    if let Some(target_text) = target_text {
        let Some(Ref::Unit(to_index)) = resolve_unit(target_text) else {
            return None;
        };
        let to = table().units[to_index].clone();
        if to.family == from.family {
            return Some(vec![linear_row(
                &amount_text,
                amount,
                Ref::Unit(from_index),
                Ref::Unit(to_index),
            )]);
        }
        let (value, convention) = if from.family == Family::Volume && to.family == Family::Mass {
            (mass_in(&to), from.note)
        } else if from.family == Family::Mass && to.family == Family::Volume {
            (volume_in(&to), to.note)
        } else {
            return None;
        };
        let convention = convention
            .map(|note| format!("  ·  {note}"))
            .unwrap_or_default();
        return Some(vec![UnitConversion {
            title: format!(
                "{amount_text} {} {} = {} {}",
                from.display,
                ingredient.label,
                fmt_number(value),
                to.display
            ),
            description: Some(format!("{note}  ·  {chart}{convention}")),
        }]);
    }
    if from.family != Family::Volume {
        return None;
    }
    let convention = from
        .note
        .map(|note| format!("  ·  {note}"))
        .unwrap_or_default();
    let mut rows = Vec::new();
    for display in ["g", "oz"] {
        if let Some(Ref::Unit(to_index)) = by_display(display) {
            let to = table().units[to_index].clone();
            if to.family == Family::Mass {
                rows.push(UnitConversion {
                    title: format!(
                        "{amount_text} {} {} = {} {}",
                        from.display,
                        ingredient.label,
                        fmt_number(mass_in(&to)),
                        to.display
                    ),
                    description: Some(format!("{note}  ·  {chart}{convention}")),
                });
            }
        }
    }
    Some(rows)
}

fn to_celsius(scale: usize, value: f64) -> f64 {
    match scale {
        0 => value,
        1 => (value - 32.0) * 5.0 / 9.0,
        _ => value - 273.15,
    }
}

fn from_celsius(scale: usize, value: f64) -> f64 {
    match scale {
        0 => value,
        1 => value * 9.0 / 5.0 + 32.0,
        _ => value + 273.15,
    }
}

fn temperature_row(amount_text: &str, amount: f64, from: usize, to: usize) -> UnitConversion {
    let celsius = to_celsius(from, amount);
    let value = from_celsius(to, celsius);
    let third = (0..SCALES.len()).find(|index| *index != from && *index != to);
    UnitConversion {
        title: format!(
            "{amount_text} {} = {} {}",
            SCALES[from].display,
            fmt_number(value),
            SCALES[to].display
        ),
        description: third.map(|index| {
            format!(
                "= {} {}",
                fmt_number(from_celsius(index, celsius)),
                SCALES[index].display
            )
        }),
    }
}

fn row_note(from: &Unit, to: &Unit) -> Option<String> {
    let mut notes: Vec<&str> = Vec::new();
    for note in [from.note, to.note].into_iter().flatten() {
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    (!notes.is_empty()).then(|| notes.join("  ·  "))
}

fn linear_row(amount_text: &str, amount: f64, from: Ref, to: Ref) -> UnitConversion {
    let (Ref::Unit(from_index), Ref::Unit(to_index)) = (from, to) else {
        return UnitConversion {
            title: String::new(),
            description: None,
        };
    };
    let from_unit = &table().units[from_index];
    let to_unit = &table().units[to_index];
    let value = amount * from_unit.factor / to_unit.factor;
    let rate = from_unit.factor / to_unit.factor;
    let base = format!(
        "1 {} = {} {}",
        from_unit.display,
        fmt_number(rate),
        to_unit.display
    );
    let description = match row_note(from_unit, to_unit) {
        Some(note) => format!("{base}  ·  {note}"),
        None => base,
    };
    UnitConversion {
        title: format!(
            "{amount_text} {} = {} {}",
            from_unit.display,
            fmt_number(value),
            to_unit.display
        ),
        description: Some(description),
    }
}

fn photon_row(amount_text: &str, amount: f64, from: Ref, to: Ref) -> Option<UnitConversion> {
    let (Ref::Unit(from_index), Ref::Unit(to_index)) = (from, to) else {
        return None;
    };
    let from_unit = &table().units[from_index];
    let to_unit = &table().units[to_index];
    let crossing = (from_unit.family == Family::Length && to_unit.family == Family::Frequency)
        || (from_unit.family == Family::Frequency && to_unit.family == Family::Length);
    if !crossing {
        return None;
    }
    let light_speed = 299_792_458.0;
    let value = light_speed / (amount * from_unit.factor * to_unit.factor);
    Some(UnitConversion {
        title: format!(
            "{amount_text} {} = {} {}",
            from_unit.display,
            fmt_number(value),
            to_unit.display
        ),
        description: Some(format!("λ · f = c  ·  {light_speed} m/s")),
    })
}

/// Conversion rows for `query`; empty when the table does not know it.
pub fn unit_conversions(query: &str) -> Vec<UnitConversion> {
    let mut s = query.trim().replace("->", " -> ").replace('→', " -> ");
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        return Vec::new();
    }
    if let Some(rows) = numeral_conversions(&s) {
        return rows;
    }
    if let Some(rows) = rate_conversion(&s) {
        return rows;
    }
    if let Some(rows) = aspect_ratio(&s) {
        return rows;
    }
    if let Some(rows) = ingredient_conversion(&s) {
        return rows;
    }
    let Some(parsed) = parse_query(&s) else {
        return Vec::new();
    };
    let Some(amount) = parse_amount(&parsed.amount_text) else {
        return Vec::new();
    };
    let target_spelling = parsed.to_token.as_deref().map(resolve_spelling);
    let raw_target = target_spelling.and_then(|spelling| spelling.reference);
    let target_family = raw_target.and_then(|reference| match reference {
        Ref::Unit(index) => Some(table().units[index].family),
        Ref::Temp(_) => None,
    });
    let spelling = resolve_spelling(&parsed.from_token);
    let known_reference = if spelling.known {
        spelling.reference
    } else {
        None
    };
    let mut from = resolve_contexts(&parsed.from_token, target_family).or(known_reference);
    if from.is_none() {
        from = resolve_scale_short(
            &parsed.from_token,
            !matches!(raw_target, Some(Ref::Temp(_))),
        );
    }
    let from_guessed = from.is_none() && spelling.reference.is_some();
    if from.is_none() {
        from = spelling.reference;
    }
    let Some(from) = from else {
        return Vec::new();
    };
    if from_guessed && parsed.to_token.is_none() && !spelling.prefix {
        return Vec::new();
    }
    if parsed.to_token.is_none() {
        return match from {
            Ref::Temp(scale_index) => SCALES[scale_index]
                .to
                .iter()
                .filter_map(|display| by_display(display))
                .filter_map(|reference| match reference {
                    Ref::Temp(index) => Some(temperature_row(
                        &parsed.amount_text,
                        amount,
                        scale_index,
                        index,
                    )),
                    _ => None,
                })
                .collect(),
            Ref::Unit(index) => {
                let source = &table().units[index];
                let family = source.family;
                source
                    .to
                    .iter()
                    .filter_map(|display| by_display(display))
                    .filter_map(|reference| match reference {
                        Ref::Unit(target_index) if table().units[target_index].family == family => {
                            Some(linear_row(&parsed.amount_text, amount, from, reference))
                        }
                        _ => None,
                    })
                    .collect()
            }
        };
    }
    let to_token = parsed.to_token.as_deref().unwrap_or("");
    let from_family = match from {
        Ref::Unit(index) => Some(table().units[index].family),
        Ref::Temp(_) => None,
    };
    let to = resolve_contexts(to_token, from_family)
        .or_else(|| match from {
            Ref::Temp(_) => resolve_scale_short(to_token, false),
            Ref::Unit(_) => None,
        })
        .or(raw_target);
    let Some(to) = to else {
        return Vec::new();
    };
    if from_guessed && !target_spelling.is_some_and(|spelling| spelling.known) {
        return Vec::new();
    }
    match (from, to) {
        (Ref::Temp(from_scale), Ref::Temp(to_scale)) => {
            vec![temperature_row(
                &parsed.amount_text,
                amount,
                from_scale,
                to_scale,
            )]
        }
        (Ref::Unit(from_index), Ref::Unit(to_index)) => {
            if let Some(photon) = photon_row(&parsed.amount_text, amount, from, to) {
                return vec![photon];
            }
            if table().units[from_index].family != table().units[to_index].family {
                return Vec::new();
            }
            vec![linear_row(&parsed.amount_text, amount, from, to)]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(query: &str) -> Vec<(String, String)> {
        unit_conversions(query)
            .into_iter()
            .map(|row| (row.title, row.description.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn temperature_and_kelvin_context() {
        assert_eq!(
            rows("20C"),
            vec![
                ("20 °C = 293.15 K".into(), "= 68 °F".into()),
                ("20 °C = 68 °F".into(), "= 293.15 K".into())
            ]
        );
        assert_eq!(
            rows("68f to c"),
            vec![("68 °F = 20 °C".into(), "= 293.15 K".into())]
        );
        assert_eq!(rows("100k to c")[0].0, "100 K = -173.15 °C");
        assert!(rows("4k").is_empty());
        assert!(rows("5 k to m").is_empty());
        assert_eq!(rows("20 kelvin to c")[0].0, "20 K = -253.15 °C");
        assert_eq!(rows("100 degF to c")[0].0, "100 °F = 37.7778 °C");
    }

    #[test]
    fn length_mass_volume_and_notes() {
        assert_eq!(rows("1 m to ft")[0].0, "1 m = 3.28084 ft");
        assert_eq!(rows("100 km to mi")[0].0, "100 km = 62.1371 mi");
        assert_eq!(rows("1 au to m")[0].0, "1 au = 149597870700 m");
        assert_eq!(rows("1 kg to lb")[0].0, "1 kg = 2.20462 lb");
        assert_eq!(
            rows("1 ton to kg")[0],
            (
                "1 ton = 907.185 kg".into(),
                "1 ton = 907.185 kg  ·  US customary (2000 lb)".into()
            )
        );
        assert_eq!(
            rows("1 cup to ml")[0],
            (
                "1 cup = 250 mL".into(),
                "1 cup = 250 mL  ·  metric (Canadian)".into()
            )
        );
        assert_eq!(
            rows("1 us cup to cup")[0],
            (
                "1 US cup = 0.946353 cup".into(),
                "1 US cup = 0.946353 cup  ·  US customary  ·  metric (Canadian)".into()
            )
        );
        assert_eq!(rows("1 imp gal to l")[0].0, "1 imp gal = 4.54609 L");
        assert_eq!(rows("1 nm")[0].0, "1 nm = 0.001 µm");
        assert_eq!(rows("1 TiB to B")[0].0, "1 TiB = 1099511627776 B");
        assert_eq!(rows("1 KiB to KB")[0].0, "1 KiB = 1.024 KB");
    }

    #[test]
    fn rates_speeds_energy_power_pressure_force_frequency_torque() {
        assert_eq!(
            rows("100 Mbit/s to MB/s"),
            vec![(
                "100 Mbit/s = 12.5 MB/s".into(),
                "1 Mbit/s = 0.125 MB/s".into()
            )]
        );
        assert_eq!(rows("100 km/h to mph")[0].0, "100 km/h = 62.1371 mph");
        assert_eq!(rows("1 kn to n")[0].0, "1 kN = 1000 N");
        assert_eq!(rows("1 kn to km/h")[0].0, "1 kn = 1.852 km/h");
        assert_eq!(
            rows("1 cal to j")[0].1,
            "1 cal = 4.184 J  ·  thermochemical (4.184 J)"
        );
        assert_eq!(rows("1 hp to w")[0].0, "1 hp = 745.7 W");
        assert_eq!(rows("1 atm to kpa")[0].0, "1 atm = 101.325 kPa");
        assert_eq!(rows("440 Hz to rpm")[0].0, "440 Hz = 26400 rpm");
        assert_eq!(rows("10 Nm to ftlb")[0].0, "10 N·m = 7.37562 ft·lb");
        assert_eq!(rows("1 nm to ftlb")[0].0, "1 N·m = 0.737562 ft·lb");
        assert_eq!(rows("1 pt to ml")[0].0, "1 pint = 473.176 mL");
        assert_eq!(rows("12 pt to px")[0].0, "12 pt = 16 px");
        assert_eq!(rows("1 g to m/s2")[0].0, "1 g = 9.80665 m/s²");
        assert_eq!(rows("1 g")[0].0, "1 g = 1000 mg");
    }

    #[test]
    fn numerals_and_composites() {
        assert_eq!(rows("255 in binary")[0].0, "0b11111111");
        assert_eq!(rows("255 in binary")[0].1, "255  ·  0xff  ·  CCLV");
        assert_eq!(rows("2026 in roman")[0].0, "MMXXVI");
        assert_eq!(rows("65 to char")[0].0, "A");
        assert!(rows("mix to decimal").is_empty());
        assert!(rows("xii to decimal").is_empty());
        assert!(rows("5000 in roman").is_empty());
        assert!(rows("10 to char").is_empty());
        assert_eq!(rows("700 nm to THz")[0].0, "700 nm = 428.275 THz");
        assert_eq!(rows("1920x1080")[0].0, "16:9");
        assert!(rows("2x4").is_empty());
        assert_eq!(
            rows("500 MB in 30 s")[0],
            (
                "500 MB in 30 s = 16.6667 MB/s".into(),
                "= 133.333 Mbit/s".into()
            )
        );
        assert_eq!(
            rows("1 cup flour to g")[0].0,
            "1 cup all-purpose flour = 132.086 g"
        );
        assert_eq!(
            rows("500 g flour to us cup")[0].0,
            "500 g all-purpose flour = 4 US cup"
        );
        assert!(rows("1 cup of coffee").is_empty());
        assert!(rows("1 cup flour to ml")[0].0.starts_with("1 cup = 250 mL"));
    }

    #[test]
    fn additional_probe_conversions_hold() {
        assert_eq!(rows("1 nm to m")[0].0, "1 nm = 1.0000e-9 m");
        assert_eq!(rows("1 micron to mm")[0].0, "1 µm = 0.001 mm");
        assert_eq!(rows("2 tbsp to tsp")[0].0, "2 tbsp = 6 tsp");
        assert_eq!(rows("120 us gal to l")[0].0, "120 gal = 454.249 L");
        assert_eq!(rows("100 kPa to bar")[0].0, "100 kPa = 1 bar");
        assert_eq!(rows("700 nm to THz")[0].0, "700 nm = 428.275 THz");
        assert_eq!(rows("1 THz to nm")[0].0, "1 THz = 299792 nm");
        assert_eq!(rows("500 MB in 30 s")[0].0, "500 MB in 30 s = 16.6667 MB/s");
        assert_eq!(rows("2 Mbit in 4 s")[0].0, "2 Mbit in 4 s = 500 kbit/s");
        assert_eq!(rows("1 stick")[0].0, "1 stick = 0.5 US cup");
        assert_eq!(rows("1 pt to ml")[0].0, "1 pint = 473.176 mL");
        assert_eq!(rows("12 pt to px")[0].0, "12 pt = 16 px");
        assert_eq!(rows("1 cup flour to ml")[0].0, "1 cup = 250 mL");
        assert_eq!(
            rows("250 g butter to cup")[0].0,
            "250 g butter = 1.04316 cup"
        );
        assert!(rows("100 m²").is_empty());
        assert!(rows("5 gallons of paint").is_empty());
    }

    #[test]
    fn non_ascii_queries_never_slice_inside_a_code_point() {
        assert!(rows("￡").is_empty());
        assert!(rows("￡ to usd").is_empty());
        assert!(rows("° to c").is_empty());
        assert!(!is_literal_shape("￡"));
        assert_eq!(parse_literal("￡"), None);
        assert!(is_literal_shape("0x10"));
        assert_eq!(rows("1 cup to ml")[0].0, "1 cup = 250 mL");
    }

    #[test]
    fn fuzzy_and_amounts() {
        assert_eq!(rows("20 cel")[0].0, "20 °C = 293.15 K");
        assert_eq!(rows("100 kilometr to mi")[0].0, "100 km = 62.1371 mi");
        assert_eq!(rows("1/2 cup to ml")[0].0, "1/2 cup = 125 mL");
        assert_eq!(rows("2 1/2 cups to ml")[0].0, "2 1/2 cup = 625 mL");
        assert_eq!(rows("1,000 m to km")[0].0, "1,000 m = 1 km");
        assert_eq!(rows("2.5e3 m to km")[0].0, "2.5e3 m = 2.5 km");
        assert!(rows("1,5 m to km").is_empty());
        assert!(rows("1 m to s").is_empty());
        assert!(rows("100 furlong to m").is_empty());
        assert!(rows("10 cny to cad").is_empty());
        assert!(rows("10 cny").is_empty());
        assert!(rows("100 usd to cad").is_empty());
        assert!(rows("100 m2").is_empty());
        assert!(rows("").is_empty());
    }
}
