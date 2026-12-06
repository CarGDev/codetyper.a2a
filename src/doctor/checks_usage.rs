//! The token meter's settings file: reported, never created or changed. An invalid file is a WARN (the meter stays
//! hidden); nothing here is ever a FAIL.
use super::{Check, Env, Status};
use crate::usage::store;

const ID: &str = "usage-meter";
const NAME: &str = "Token meter";

pub fn usage_meter(env: &Env) -> Check {
    match store::load(&env.host.usage_config) {
        Ok(cfg) if cfg.enabled => Check::new(ID, NAME, Status::Pass, "on"),
        Ok(_) => Check::new(ID, NAME, Status::Pass, "off"),
        Err(e) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!("{e}; the meter stays hidden (fix or remove usage.json)"),
        ),
    }
}
