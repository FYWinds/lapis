use lapis_signer_api::Describe;
use serde::{Deserialize, Serialize};

/// Which release of the service's own client requests look like.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub appver: String,
    pub user_agent: String,
    pub mconfig_key: String,
}

impl Version {
    /// Known when this was written; for when no sign service ever said better.
    pub fn builtin() -> Self {
        Self {
            appver: "3.1.43.205627".to_owned(),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 \
                         (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 \
                         NeteaseMusicDesktop/3.1.43.205627"
                .to_owned(),
            mconfig_key: "IuRPVVmc3WWul9fT".to_owned(),
        }
    }
}

impl From<Describe> for Version {
    fn from(describe: Describe) -> Self {
        Self {
            appver: describe.appver,
            user_agent: describe.user_agent,
            mconfig_key: describe.mconfig_key,
        }
    }
}
