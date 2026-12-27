use serde_json::Value;
use std::time::Duration;

const CONFIG_DURATION_FIELDS: &[&str] = &[
    "expire",
    "file_age_max",
    "file_age_min",
    "housekeeping",
    "message_age_max",
    "nodupe_ttl",
    "post_message_age_max",
    "retry_ttl",
    "scheduled_interval",
    "sleep",
    "timeout",
];

/// Render a duration using humantime's compact human-readable representation.
pub fn format_duration(duration: Duration) -> String {
    humantime::format_duration(duration).to_string()
}

/// Replace serialized `Duration` tuples in a config JSON value with display strings.
pub fn humanize_config_duration_fields(config: &mut Value) -> Result<(), serde_json::Error> {
    let Some(fields) = config.as_object_mut() else {
        return Ok(());
    };

    for field in CONFIG_DURATION_FIELDS {
        let Some(value) = fields.get_mut(*field) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let duration: Duration = serde_json::from_value(value.clone())?;
        *value = Value::String(format_duration(duration));
    }
    humanize_subscription_expiries(config);
    humanize_publisher_durations(config);
    Ok(())
}

/// Restore the display strings emitted by `sr4p show` so the UI can deserialize `Config`.
pub fn restore_config_duration_fields(config: &mut Value) -> Result<(), String> {
    let Some(fields) = config.as_object_mut() else {
        return Ok(());
    };

    for field in CONFIG_DURATION_FIELDS {
        let Some(value) = fields.get_mut(*field) else {
            continue;
        };
        let Some(text) = value.as_str() else {
            continue;
        };
        let duration =
            humantime::parse_duration(text).map_err(|error| format!("Invalid human-readable duration for {field}: {error}"))?;
        *value = serde_json::to_value(duration).map_err(|error| error.to_string())?;
    }
    restore_subscription_expiries(config)?;
    restore_publisher_durations(config)?;
    Ok(())
}

fn humanize_subscription_expiries(config: &mut Value) {
    let Some(subscriptions) = config.get_mut("subscriptions").and_then(Value::as_array_mut) else {
        return;
    };
    for subscription in subscriptions {
        let Some(expire) = subscription.get_mut("queue").and_then(|queue| queue.get_mut("expire")) else {
            continue;
        };
        let Some(seconds) = expire.as_f64() else {
            continue;
        };
        if let Ok(duration) = Duration::try_from_secs_f64(seconds) {
            *expire = Value::String(format_duration(duration));
        }
    }
}

fn restore_subscription_expiries(config: &mut Value) -> Result<(), String> {
    let Some(subscriptions) = config.get_mut("subscriptions").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for subscription in subscriptions {
        let Some(expire) = subscription.get_mut("queue").and_then(|queue| queue.get_mut("expire")) else {
            continue;
        };
        let Some(text) = expire.as_str() else {
            continue;
        };
        let duration =
            humantime::parse_duration(text).map_err(|error| format!("Invalid human-readable subscription expiry: {error}"))?;
        let seconds = serde_json::Number::from_f64(duration.as_secs_f64())
            .ok_or_else(|| "Subscription expiry is not a finite number".to_string())?;
        *expire = Value::Number(seconds);
    }
    Ok(())
}

fn humanize_publisher_durations(config: &mut Value) {
    let Some(publishers) = config.get_mut("publishers").and_then(Value::as_array_mut) else {
        return;
    };
    for publisher in publishers {
        for field in ["message_age_max", "timeout"] {
            let Some(value) = publisher.get_mut(field) else {
                continue;
            };
            let Some(seconds) = value.as_u64() else {
                continue;
            };
            *value = Value::String(format_duration(Duration::from_secs(seconds)));
        }
    }
}

fn restore_publisher_durations(config: &mut Value) -> Result<(), String> {
    let Some(publishers) = config.get_mut("publishers").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for publisher in publishers {
        for field in ["message_age_max", "timeout"] {
            let Some(value) = publisher.get_mut(field) else {
                continue;
            };
            let Some(text) = value.as_str() else {
                continue;
            };
            let duration = humantime::parse_duration(text)
                .map_err(|error| format!("Invalid human-readable publisher duration for {field}: {error}"))?;
            if duration.subsec_nanos() != 0 {
                return Err(format!("Publisher duration {field} must have whole-second precision"));
            }
            let seconds = u32::try_from(duration.as_secs())
                .map_err(|_| format!("Publisher duration {field} exceeds its supported range"))?;
            *value = Value::Number(seconds.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_duration_fields_are_human_readable_and_round_trip() {
        let mut config = serde_json::json!({
            "sleep": [65, 250_000_000],
            "timeout": [300, 0],
            "expire": null,
            "subscriptions": [{"queue": {"expire": 86400.0}}],
            "publishers": [{"timeout": 300, "message_age_max": 0}],
        });

        humanize_config_duration_fields(&mut config).unwrap();
        assert_eq!(config["sleep"], "1m 5s 250ms");
        assert_eq!(config["timeout"], "5m");
        assert!(config["expire"].is_null());
        assert_eq!(config["subscriptions"][0]["queue"]["expire"], "1day");
        assert_eq!(config["publishers"][0]["timeout"], "5m");
        assert_eq!(config["publishers"][0]["message_age_max"], "0s");

        restore_config_duration_fields(&mut config).unwrap();
        assert_eq!(
            serde_json::from_value::<Duration>(config["sleep"].clone()).unwrap(),
            Duration::new(65, 250_000_000)
        );
        assert_eq!(
            serde_json::from_value::<Duration>(config["timeout"].clone()).unwrap(),
            Duration::from_secs(300)
        );
        assert!(config["expire"].is_null());
        assert_eq!(config["subscriptions"][0]["queue"]["expire"].as_f64(), Some(86400.0));
        assert_eq!(config["publishers"][0]["timeout"].as_u64(), Some(300));
        assert_eq!(config["publishers"][0]["message_age_max"].as_u64(), Some(0));
    }
}
