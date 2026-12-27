use super::{Family, Unit};

pub(super) fn unit_defs() -> Vec<Unit> {
    let mut out = Vec::with_capacity(131);
    length_units(&mut out);
    mass_units(&mut out);
    volume_units_a(&mut out);
    volume_units_b(&mut out);
    data_units(&mut out);
    data_rate_units(&mut out);
    speed_units(&mut out);
    time_units(&mut out);
    energy_units(&mut out);
    power_units(&mut out);
    pressure_units(&mut out);
    force_units(&mut out);
    frequency_units(&mut out);
    torque_units(&mut out);
    typography_units(&mut out);
    acceleration_units(&mut out);
    out
}

fn add(
    out: &mut Vec<Unit>,
    family: Family,
    display: &'static str,
    factor: f64,
    names: &'static [&'static str],
    to: &'static [&'static str],
    note: Option<&'static str>,
) {
    out.push(Unit {
        family,
        display,
        factor,
        names,
        to,
        note,
    });
}

fn length_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Length,
        "mm",
        0.001,
        &["mm", "millimetre", "millimeter"],
        &["cm", "in"],
        None,
    );
    add(
        out,
        Length,
        "cm",
        0.01,
        &["cm", "centimetre", "centimeter"],
        &["mm", "in"],
        None,
    );
    add(
        out,
        Length,
        "m",
        1.0,
        &["m", "metre", "meter"],
        &["cm", "ft"],
        None,
    );
    add(
        out,
        Length,
        "km",
        1000.0,
        &["km", "kilometre", "kilometer"],
        &["m", "mi"],
        None,
    );
    add(
        out,
        Length,
        "in",
        0.0254,
        &["in", "inch", "inches"],
        &["cm", "mm"],
        None,
    );
    add(
        out,
        Length,
        "ft",
        0.3048,
        &["ft", "foot", "feet"],
        &["m", "in"],
        None,
    );
    add(
        out,
        Length,
        "yd",
        0.9144,
        &["yd", "yard"],
        &["m", "ft"],
        None,
    );
    add(
        out,
        Length,
        "mi",
        1609.344,
        &["mi", "mile"],
        &["km", "m"],
        None,
    );
    add(
        out,
        Length,
        "nmi",
        1852.0,
        &["nmi", "nauticalmile"],
        &["km", "mi"],
        None,
    );
    add(
        out,
        Length,
        "µm",
        1e-6,
        &["µm", "um", "micrometre", "micrometer", "micron"],
        &["mm", "in"],
        None,
    );
    add(
        out,
        Length,
        "nm",
        1e-9,
        &["nm", "nanometre", "nanometer"],
        &["µm", "mm"],
        None,
    );
    add(
        out,
        Length,
        "au",
        149_597_870_700.0,
        &["au", "astronomicalunit"],
        &["km", "mi"],
        None,
    );
    add(
        out,
        Length,
        "ly",
        9_460_730_472_580_800.0,
        &["ly", "lightyear"],
        &["km", "au"],
        None,
    );
}

fn mass_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Mass,
        "mg",
        1e-6,
        &["mg", "milligramme", "milligram"],
        &["g", "oz"],
        None,
    );
    add(
        out,
        Mass,
        "g",
        0.001,
        &["g", "gramme", "gram"],
        &["mg", "oz"],
        None,
    );
    add(
        out,
        Mass,
        "kg",
        1.0,
        &["kg", "kilogramme", "kilogram"],
        &["g", "lb"],
        None,
    );
    add(
        out,
        Mass,
        "t",
        1000.0,
        &["t", "tonne", "metricton"],
        &["kg", "lb"],
        None,
    );
    add(
        out,
        Mass,
        "lb",
        0.45359237,
        &["lb", "pound"],
        &["kg", "g"],
        None,
    );
    add(
        out,
        Mass,
        "oz",
        0.028349523125,
        &["oz", "ounce"],
        &["g", "lb"],
        None,
    );
    add(
        out,
        Mass,
        "st",
        6.35029318,
        &["st", "stone"],
        &["kg", "lb"],
        None,
    );
    add(
        out,
        Mass,
        "ton",
        907.18474,
        &["ton", "shortton", "uston"],
        &["kg", "lb"],
        Some("US customary (2000 lb)"),
    );
    add(
        out,
        Mass,
        "long ton",
        1016.0469088,
        &["longton", "imperialton"],
        &["kg", "lb"],
        Some("imperial (2240 lb)"),
    );
    add(
        out,
        Mass,
        "µg",
        1e-9,
        &["µg", "ug", "microgramme", "microgram"],
        &["mg", "g"],
        None,
    );
    add(
        out,
        Mass,
        "ct",
        0.0002,
        &["ct", "carat"],
        &["g", "mg"],
        None,
    );
    add(
        out,
        Mass,
        "gr",
        0.00006479891,
        &["gr", "grain"],
        &["mg", "g"],
        None,
    );
    add(
        out,
        Mass,
        "slug",
        (0.45359237 * 9.80665) / 0.3048,
        &["slug"],
        &["kg", "lb"],
        None,
    );
}

fn volume_units_a(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Volume,
        "mL",
        0.001,
        &["ml", "millilitre", "milliliter"],
        &["L", "fl oz"],
        None,
    );
    add(
        out,
        Volume,
        "L",
        1.0,
        &["l", "litre", "liter"],
        &["mL", "gal"],
        None,
    );
    add(
        out,
        Volume,
        "tsp",
        0.005,
        &["tsp", "teaspoon"],
        &["mL", "US tsp"],
        Some("metric (Canadian)"),
    );
    add(
        out,
        Volume,
        "tbsp",
        0.015,
        &["tbsp", "tablespoon"],
        &["mL", "US tbsp"],
        Some("metric (Canadian)"),
    );
    add(
        out,
        Volume,
        "cup",
        0.25,
        &["cup"],
        &["mL", "US cup"],
        Some("metric (Canadian)"),
    );
    add(
        out,
        Volume,
        "US tsp",
        0.00492892159375,
        &["us tsp", "us teaspoon"],
        &["mL", "tsp"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "US tbsp",
        0.01478676478125,
        &["us tbsp", "us tablespoon"],
        &["mL", "tbsp"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "US cup",
        0.2365882365,
        &["us cup"],
        &["mL", "cup"],
        Some("US customary"),
    );
}

fn volume_units_b(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Volume,
        "fl oz",
        0.0295735295625,
        &["fl oz", "fluidounce", "us fl oz"],
        &["mL", "tbsp"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "pint",
        0.473176473,
        &["pint", "pt", "us pint"],
        &["mL", "cup"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "qt",
        0.946352946,
        &["qt", "quart", "us qt", "us quart"],
        &["L", "cup"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "gal",
        3.785411784,
        &["gal", "gallon", "us gal", "us gallon"],
        &["L", "pint"],
        Some("US customary"),
    );
    add(
        out,
        Volume,
        "stick",
        0.11829411825,
        &["stick"],
        &["US cup", "mL"],
        Some("US customary (1/2 US cup)"),
    );
    add(
        out,
        Volume,
        "imp gal",
        4.54609,
        &["imp gal", "imperial gallon", "imp gallon"],
        &["L", "gal"],
        Some("imperial"),
    );
    add(
        out,
        Volume,
        "imp pint",
        0.56826125,
        &["imp pint", "imperial pint"],
        &["mL", "pint"],
        Some("imperial"),
    );
    add(
        out,
        Volume,
        "imp fl oz",
        0.0284130625,
        &["imp fl oz", "imperial fluid ounce", "imp fluid ounce"],
        &["mL", "fl oz"],
        Some("imperial"),
    );
}

fn data_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(out, Data, "bit", 0.125, &["bit", "b"], &["B"], None);
    add(
        out,
        Data,
        "kbit",
        125.0,
        &["kbit", "kilobit"],
        &["kB", "bit"],
        None,
    );
    add(
        out,
        Data,
        "Mbit",
        125_000.0,
        &["mbit", "megabit"],
        &["MB", "kbit"],
        None,
    );
    add(
        out,
        Data,
        "Gbit",
        125_000_000.0,
        &["gbit", "gigabit"],
        &["MB", "Mbit"],
        None,
    );
    add(out, Data, "B", 1.0, &["B", "byte"], &["KB", "KiB"], None);
    add(
        out,
        Data,
        "KB",
        1000.0,
        &["KB", "kilobyte"],
        &["MB", "KiB"],
        None,
    );
    add(
        out,
        Data,
        "MB",
        1e6,
        &["MB", "megabyte"],
        &["GB", "MiB"],
        None,
    );
    add(
        out,
        Data,
        "GB",
        1e9,
        &["GB", "gigabyte"],
        &["TB", "GiB"],
        None,
    );
    add(
        out,
        Data,
        "TB",
        1e12,
        &["TB", "terabyte"],
        &["GB", "TiB"],
        None,
    );
    add(
        out,
        Data,
        "PB",
        1e15,
        &["PB", "petabyte"],
        &["TB", "PiB"],
        None,
    );
    add(
        out,
        Data,
        "KiB",
        1024.0,
        &["KiB", "kibibyte"],
        &["kB", "B"],
        None,
    );
    add(
        out,
        Data,
        "MiB",
        1_048_576.0,
        &["MiB", "mebibyte"],
        &["MB", "KiB"],
        None,
    );
    add(
        out,
        Data,
        "GiB",
        1_073_741_824.0,
        &["GiB", "gibibyte"],
        &["GB", "MiB"],
        None,
    );
    add(
        out,
        Data,
        "TiB",
        1_099_511_627_776.0,
        &["TiB", "tebibyte"],
        &["TB", "GiB"],
        None,
    );
    add(
        out,
        Data,
        "PiB",
        1_125_899_906_842_624.0,
        &["PiB", "pebibyte"],
        &["PB", "TiB"],
        None,
    );
}

fn data_rate_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        DataRate,
        "bit/s",
        0.125,
        &["bit/s", "bps"],
        &["B/s"],
        None,
    );
    add(
        out,
        DataRate,
        "kbit/s",
        125.0,
        &["kbit/s", "kbps"],
        &["kB/s"],
        None,
    );
    add(
        out,
        DataRate,
        "Mbit/s",
        125_000.0,
        &["Mbit/s", "Mbps"],
        &["MB/s", "Gbit/s"],
        None,
    );
    add(
        out,
        DataRate,
        "Gbit/s",
        125_000_000.0,
        &["Gbit/s", "Gbps"],
        &["MB/s", "GB/s"],
        None,
    );
    add(
        out,
        DataRate,
        "B/s",
        1.0,
        &["B/s", "byte/s", "Bps"],
        &["bit/s", "kB/s"],
        None,
    );
    add(
        out,
        DataRate,
        "kB/s",
        1000.0,
        &["kB/s", "kilobyte/s"],
        &["kbit/s", "MB/s"],
        None,
    );
    add(
        out,
        DataRate,
        "MB/s",
        1e6,
        &["MB/s", "MBps"],
        &["Mbit/s", "GB/s"],
        None,
    );
    add(
        out,
        DataRate,
        "GB/s",
        1e9,
        &["GB/s", "GBps"],
        &["MB/s", "Gbit/s"],
        None,
    );
    add(
        out,
        DataRate,
        "TB/s",
        1e12,
        &["TB/s", "TBps"],
        &["GB/s", "Gbit/s"],
        None,
    );
}

fn speed_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Speed,
        "m/s",
        1.0,
        &["m/s", "metre/s", "meter/s"],
        &["km/h", "mph"],
        None,
    );
    add(
        out,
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
        out,
        Speed,
        "mph",
        1609.344 / 3600.0,
        &["mph", "mi/hr", "mile/h", "miles/h"],
        &["km/h", "m/s"],
        None,
    );
    add(
        out,
        Speed,
        "kn",
        1852.0 / 3600.0,
        &["kn", "knot"],
        &["km/h", "mph"],
        None,
    );
    add(
        out,
        Speed,
        "ft/s",
        0.3048,
        &["ft/s", "foot/s", "feet/s"],
        &["m/s", "km/h"],
        None,
    );
}

fn time_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Time,
        "ns",
        1e-9,
        &["ns", "nanosecond"],
        &["µs", "ms"],
        None,
    );
    add(
        out,
        Time,
        "µs",
        1e-6,
        &["µs", "us", "microsecond"],
        &["ms", "s"],
        None,
    );
    add(out, Time, "ms", 0.001, &["ms", "millisecond"], &["s"], None);
    add(
        out,
        Time,
        "s",
        1.0,
        &["s", "sec", "second"],
        &["min", "h"],
        None,
    );
    add(
        out,
        Time,
        "min",
        60.0,
        &["min", "minute"],
        &["h", "s"],
        None,
    );
    add(
        out,
        Time,
        "h",
        3600.0,
        &["h", "hr", "hour"],
        &["min", "d"],
        None,
    );
    add(out, Time, "d", 86_400.0, &["d", "day"], &["h", "wk"], None);
    add(
        out,
        Time,
        "wk",
        604_800.0,
        &["wk", "week"],
        &["d", "h"],
        None,
    );
    add(
        out,
        Time,
        "fortnight",
        1_209_600.0,
        &["fortnight"],
        &["d", "wk"],
        None,
    );
    add(
        out,
        Time,
        "yr",
        31_557_600.0,
        &["yr", "year", "julianyear"],
        &["d", "wk"],
        Some("Julian year (365.25 d)"),
    );
    add(
        out,
        Time,
        "decade",
        315_576_000.0,
        &["decade"],
        &["yr", "d"],
        None,
    );
    add(
        out,
        Time,
        "century",
        3_155_760_000.0,
        &["century"],
        &["decade", "yr"],
        None,
    );
}

fn energy_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(out, Energy, "J", 1.0, &["j", "joule"], &["kJ", "cal"], None);
    add(
        out,
        Energy,
        "kJ",
        1000.0,
        &["kj", "kilojoule"],
        &["J", "kcal"],
        None,
    );
    add(
        out,
        Energy,
        "MJ",
        1e6,
        &["mj", "megajoule"],
        &["kJ", "kWh"],
        None,
    );
    add(
        out,
        Energy,
        "cal",
        4.184,
        &["cal", "calorie"],
        &["J", "kJ"],
        Some("thermochemical (4.184 J)"),
    );
    add(
        out,
        Energy,
        "kcal",
        4184.0,
        &["kcal", "kilocalorie", "foodcalorie"],
        &["kJ", "cal"],
        Some("thermochemical (4184 J)"),
    );
    add(
        out,
        Energy,
        "Wh",
        3600.0,
        &["wh", "watthour"],
        &["J", "kWh"],
        None,
    );
    add(
        out,
        Energy,
        "kWh",
        3.6e6,
        &["kwh", "kilowatthour"],
        &["MJ", "kcal"],
        None,
    );
    add(
        out,
        Energy,
        "BTU",
        1055.05585262,
        &["btu", "britishthermalunit"],
        &["J", "kJ"],
        Some("IT (1055.05585262 J)"),
    );
    add(
        out,
        Energy,
        "therm",
        105_505_585.262,
        &["therm"],
        &["kWh", "MJ"],
        Some("IT (100 000 BTU)"),
    );
    add(
        out,
        Energy,
        "eV",
        1.602176634e-19,
        &["ev", "electronvolt"],
        &["J"],
        None,
    );
}

fn power_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(out, Power, "W", 1.0, &["w", "watt"], &["kW", "hp"], None);
    add(
        out,
        Power,
        "kW",
        1000.0,
        &["kw", "kilowatt"],
        &["W", "hp"],
        None,
    );
    add(
        out,
        Power,
        "MW",
        1e6,
        &["mw", "megawatt"],
        &["kW", "hp"],
        None,
    );
    add(
        out,
        Power,
        "hp",
        550.0 * 0.3048 * 0.45359237 * 9.80665,
        &["hp", "horsepower", "mechanicalhorsepower"],
        &["kW", "W"],
        Some("mechanical (550 ft·lbf/s)"),
    );
    add(
        out,
        Power,
        "PS",
        735.49875,
        &["ps", "metrichorsepower"],
        &["kW", "hp"],
        Some("metric (75 kgf·m/s)"),
    );
    add(
        out,
        Power,
        "BTU/h",
        0.2930710701722222,
        &["btu/h", "btuh"],
        &["W", "kW"],
        None,
    );
}

fn pressure_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Pressure,
        "Pa",
        1.0,
        &["pa", "pascal"],
        &["kPa", "psi"],
        None,
    );
    add(
        out,
        Pressure,
        "hPa",
        100.0,
        &["hpa", "hectopascal"],
        &["Pa", "mmHg"],
        None,
    );
    add(
        out,
        Pressure,
        "kPa",
        1000.0,
        &["kpa", "kilopascal"],
        &["Pa", "psi"],
        None,
    );
    add(
        out,
        Pressure,
        "MPa",
        1e6,
        &["mpa", "megapascal"],
        &["bar", "psi"],
        None,
    );
    add(out, Pressure, "bar", 1e5, &["bar"], &["psi", "kPa"], None);
    add(
        out,
        Pressure,
        "mbar",
        100.0,
        &["mbar", "millibar"],
        &["hPa", "Pa"],
        None,
    );
    add(
        out,
        Pressure,
        "atm",
        101_325.0,
        &["atm", "atmosphere"],
        &["kPa", "psi"],
        None,
    );
    add(
        out,
        Pressure,
        "psi",
        (0.45359237 * 9.80665) / (0.0254_f64 * 0.0254),
        &["psi", "poundpersquareinch"],
        &["bar", "kPa"],
        None,
    );
    add(
        out,
        Pressure,
        "torr",
        101_325.0 / 760.0,
        &["torr"],
        &["Pa", "mmHg"],
        None,
    );
    add(
        out,
        Pressure,
        "mmHg",
        133.322387415,
        &["mmhg", "millimetreofmercury", "millimeterofmercury"],
        &["Pa", "torr"],
        Some("conventional (133.322387415 Pa)"),
    );
    add(
        out,
        Pressure,
        "inHg",
        3386.388640341,
        &["inhg", "inchofmercury"],
        &["kPa", "hPa"],
        None,
    );
}

fn force_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Force,
        "N",
        1.0,
        &["n", "newton"],
        &["lbf", "kgf"],
        None,
    );
    add(
        out,
        Force,
        "kN",
        1000.0,
        &["kilonewton"],
        &["N", "lbf"],
        None,
    );
    add(
        out,
        Force,
        "dyn",
        1e-5,
        &["dyn", "dyne"],
        &["N", "lbf"],
        None,
    );
    add(
        out,
        Force,
        "lbf",
        0.45359237 * 9.80665,
        &["lbf", "poundforce"],
        &["N", "kgf"],
        None,
    );
    add(
        out,
        Force,
        "kgf",
        9.80665,
        &["kgf", "kilogramforce", "kilopond"],
        &["N", "lbf"],
        None,
    );
}

fn frequency_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Frequency,
        "Hz",
        1.0,
        &["hz", "hertz"],
        &["kHz", "rpm"],
        None,
    );
    add(
        out,
        Frequency,
        "kHz",
        1000.0,
        &["khz", "kilohertz"],
        &["Hz", "MHz"],
        None,
    );
    add(
        out,
        Frequency,
        "MHz",
        1e6,
        &["mhz", "megahertz"],
        &["kHz", "GHz"],
        None,
    );
    add(
        out,
        Frequency,
        "GHz",
        1e9,
        &["ghz", "gigahertz"],
        &["MHz", "Hz"],
        None,
    );
    add(
        out,
        Frequency,
        "THz",
        1e12,
        &["thz", "terahertz"],
        &["GHz", "MHz"],
        None,
    );
    add(
        out,
        Frequency,
        "rpm",
        1.0 / 60.0,
        &["rpm", "revolutionsperminute"],
        &["Hz", "kHz"],
        None,
    );
}

fn torque_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Torque,
        "N·m",
        1.0,
        &["newtonmetre", "newtonmeter", "n·m"],
        &["ft·lb", "in·lb"],
        None,
    );
    add(
        out,
        Torque,
        "ft·lb",
        0.3048 * 0.45359237 * 9.80665,
        &["ftlb", "ft·lb", "lbft", "lbf·ft", "footpound"],
        &["N·m", "in·lb"],
        None,
    );
    add(
        out,
        Torque,
        "in·lb",
        (0.3048 * 0.45359237 * 9.80665) / 12.0,
        &["inlb", "in·lb", "inchpound"],
        &["N·m", "ft·lb"],
        None,
    );
    add(
        out,
        Torque,
        "kgf·m",
        9.80665,
        &["kgfm", "kgf·m", "kilogramforcemetre"],
        &["N·m", "ft·lb"],
        None,
    );
}

fn typography_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Typography,
        "px",
        1.0,
        &["px", "pixel"],
        &["pt", "pc"],
        None,
    );
    add(
        out,
        Typography,
        "pt",
        4.0 / 3.0,
        &["point", "typographicpoint"],
        &["px", "pc"],
        None,
    );
    add(
        out,
        Typography,
        "pc",
        16.0,
        &["pc", "pica"],
        &["pt", "px"],
        None,
    );
}

fn acceleration_units(out: &mut Vec<Unit>) {
    use Family::*;
    add(
        out,
        Acceleration,
        "m/s²",
        1.0,
        &["m/s2", "m/s²", "metre/s2", "meter/s2", "metrepersecond2"],
        &["ft/s²", "g"],
        None,
    );
    add(
        out,
        Acceleration,
        "ft/s²",
        0.3048,
        &["ft/s2", "ft/s²", "foot/s2"],
        &["m/s²", "g"],
        None,
    );
    add(
        out,
        Acceleration,
        "g",
        9.80665,
        &["gee", "gforce", "gravity", "standardgravity"],
        &["m/s²", "ft/s²"],
        Some("standard gravity (9.80665 m/s²)"),
    );
}
