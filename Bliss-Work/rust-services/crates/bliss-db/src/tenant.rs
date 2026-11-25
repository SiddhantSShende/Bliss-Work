//! Tenant identity. Typed, so a tenant-scoped transaction cannot even be started
//! without a valid org id, and so the value bound into `app.org_id` is always a
//! canonical UUID (the policies compare it with `::uuid`; a malformed string would be
//! a runtime error inside Postgres instead of a rejected request here).

use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

use crate::error::DbError;

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub struct $name(Uuid);

        impl $name {
            pub const fn new(id: Uuid) -> Self {
                Self(id)
            }

            pub fn parse(s: &str) -> Result<Self, DbError> {
                Uuid::parse_str(s).map(Self).map_err(|_| DbError::InvalidId(stringify!($name)))
            }

            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // Canonical lowercase hyphenated form.
                self.0.hyphenated().fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = DbError;
            fn from_str(s: &str) -> Result<Self, DbError> {
                Self::parse(s)
            }
        }

        impl From<Uuid> for $name {
            fn from(u: Uuid) -> Self {
                Self(u)
            }
        }
    };
}

id_type!(
    /// An organization (the tenant). Bound to `app.org_id`.
    OrgId
);
id_type!(
    /// A calling user, for the few policies that scope by participant (messaging calls).
    /// Bound to `app.user_id`.
    UserId
);

/// Who a transaction acts for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Tenant {
    pub org: OrgId,
    /// Set only where a policy keys on the caller (messaging-svc's call tables).
    pub caller: Option<UserId>,
}

impl Tenant {
    pub const fn new(org: OrgId) -> Self {
        Self { org, caller: None }
    }

    pub const fn with_caller(mut self, user: UserId) -> Self {
        self.caller = Some(user);
        self
    }
}

impl From<OrgId> for Tenant {
    fn from(org: OrgId) -> Self {
        Self::new(org)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_parse_canonicalise_and_reject_garbage() {
        let o = OrgId::parse("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE").unwrap();
        assert_eq!(
            o.to_string(),
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "canonical lowercase"
        );
        assert_eq!(
            OrgId::parse("aaaaaaaabbbbccccddddeeeeeeeeeeee").unwrap(),
            o,
            "simple form accepted"
        );
        for bad in [
            "",
            "not-a-uuid",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee-x",
            "'; DROP TABLE t; --",
            "00000000-0000-0000-0000-00000000000g",
        ] {
            assert_eq!(
                OrgId::parse(bad).unwrap_err(),
                DbError::InvalidId("OrgId"),
                "{bad:?}"
            );
        }
        assert_eq!(
            UserId::parse("x").unwrap_err(),
            DbError::InvalidId("UserId")
        );
    }

    #[test]
    fn tenant_builder() {
        let (o, u) = (OrgId::new(Uuid::nil()), UserId::new(Uuid::max()));
        assert_eq!(Tenant::new(o).caller, None);
        assert_eq!(Tenant::new(o).with_caller(u).caller, Some(u));
        assert_eq!(Tenant::from(o), Tenant::new(o));
    }
}
