use embassy_time::Duration;

pub(crate) struct Config {
    /// Wie lange das Gerät im Leerlauf bleibt bevor es sich in leichten Ruhezustand versetzt
    idle_time: Duration,

    /// Wie lange das Gerät im leichten Ruhezustand bleibt bevor es sich in tiefen Ruhezustand versetzt
    light_sleep_time: Duration,


}