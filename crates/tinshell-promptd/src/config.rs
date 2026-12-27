//! Promptd config. The schema declares no keys and rejects every write.

tinshell_config::app_config!(
    "promptd",
    "../config.schema.json",
    "../config.defaults.json"
);
