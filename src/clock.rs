use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Formatea un instante en la zona horaria del sistema. jiff cachea la zona, así
/// que llamarlo en cada dibujado no relee `/etc/localtime`.
pub fn local(ts: Timestamp, format: &str) -> String {
    ts.to_zoned_datetime(TimeZone::system()).strftime(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatea_con_milisegundos() {
        let text = local(Timestamp::now(), "%H:%M:%S%.3f");
        assert_eq!(text.len(), "12:34:56.789".len(), "{text}");
    }
}
