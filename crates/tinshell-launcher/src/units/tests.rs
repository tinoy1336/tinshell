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
