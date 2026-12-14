use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::ops::Deref;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractValidationError {
    pub field: &'static str,
    pub message: String,
}

impl ContractValidationError {
    pub fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

impl fmt::Display for ContractValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}: {}", self.field, self.message)
    }
}

impl std::error::Error for ContractValidationError {}

macro_rules! define_non_empty_id {
    ($name:ident, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn try_new(value: impl Into<String>) -> Result<Self, ContractValidationError> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err(ContractValidationError::new(
                        $label,
                        "must not be empty or whitespace",
                    ));
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Self::try_new(value).map_err(serde::de::Error::custom)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = ContractValidationError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::try_new(value)
            }
        }

        impl FromStr for $name {
            type Err = ContractValidationError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::try_new(s)
            }
        }
    };
}

// Tenancy / Context IDs
define_non_empty_id!(TenantId, "tenantId");
define_non_empty_id!(CreatorId, "creatorId");
define_non_empty_id!(CellId, "cellId");
define_non_empty_id!(OrganizationId, "organizationId");
define_non_empty_id!(ActorId, "actorId");
define_non_empty_id!(RequestId, "requestId");

// Integration Resource IDs
define_non_empty_id!(ApplicationId, "applicationId");
define_non_empty_id!(ConnectionId, "connectionId");
define_non_empty_id!(DestinationId, "destinationId");
define_non_empty_id!(InventoryId, "inventoryId");
define_non_empty_id!(InventoryItemId, "inventoryItemId");
define_non_empty_id!(PreviewId, "previewId");
define_non_empty_id!(ApprovalId, "approvalId");
define_non_empty_id!(OperationId, "operationId");
define_non_empty_id!(JobId, "jobId");
define_non_empty_id!(ReceiptId, "receiptId");
define_non_empty_id!(WorkId, "workId");
define_non_empty_id!(EventId, "eventId");
define_non_empty_id!(AttemptId, "attemptId");
define_non_empty_id!(AssetId, "assetId");
define_non_empty_id!(DeliveryId, "deliveryId");
define_non_empty_id!(RemoteReceiptId, "remoteReceiptId");

// Non-empty checked string wrapper
define_non_empty_id!(NonEmptyString, "nonEmptyString");

/// Non-empty label string (1..=120 characters, not whitespace-only).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct LabelString(String);

impl LabelString {
    pub const MAX_CHARS: usize = 120;

    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractValidationError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ContractValidationError::new(
                "label",
                "must not be empty or whitespace",
            ));
        }
        if value.chars().count() > Self::MAX_CHARS {
            return Err(ContractValidationError::new(
                "label",
                format!("must not exceed {} characters", Self::MAX_CHARS),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl<'de> Deserialize<'de> for LabelString {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for LabelString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for LabelString {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Deref for LabelString {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Local return path starting with `/` (rejects protocol-relative `//` and backslashes).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct LocalReturnPath(String);

impl LocalReturnPath {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractValidationError> {
        let value = value.into();
        if !value.starts_with('/') || value.starts_with("//") || value.contains('\\') {
            return Err(ContractValidationError::new(
                "returnPath",
                "must be a relative local path starting with a single '/'",
            ));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(ContractValidationError::new(
                "returnPath",
                "must not contain control characters",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl<'de> Deserialize<'de> for LocalReturnPath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for LocalReturnPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for LocalReturnPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Provider identifier matching `^INT-[0-9]{2}$`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ProviderId(String);

impl ProviderId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractValidationError> {
        let value = value.into();
        let bytes = value.as_bytes();
        let valid = bytes.len() == 6
            && &bytes[0..4] == b"INT-"
            && bytes[4].is_ascii_digit()
            && bytes[5].is_ascii_digit();
        if !valid {
            return Err(ContractValidationError::new(
                "providerId",
                "must match ^INT-[0-9]{2}$",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ProviderId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ProviderId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// RFC3339 / ISO-8601 date-time string wrapper.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct IsoTimestamp(String);

impl IsoTimestamp {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractValidationError> {
        let value = value.into();
        if !Self::is_valid_rfc3339(&value) {
            return Err(ContractValidationError::new(
                "timestamp",
                "must be an RFC3339 date-time string",
            ));
        }
        Ok(Self(value))
    }

    fn parse_two_digits(a: u8, b: u8) -> Option<u8> {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            Some((a - b'0') * 10 + (b - b'0'))
        } else {
            None
        }
    }

    fn parse_four_digits(bytes: &[u8]) -> Option<u16> {
        if bytes.len() == 4 && bytes.iter().all(u8::is_ascii_digit) {
            Some(
                u16::from(bytes[0] - b'0') * 1000
                    + u16::from(bytes[1] - b'0') * 100
                    + u16::from(bytes[2] - b'0') * 10
                    + u16::from(bytes[3] - b'0'),
            )
        } else {
            None
        }
    }

    fn is_leap_year(year: u16) -> bool {
        (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
    }

    fn days_in_month(year: u16, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 0,
        }
    }

    fn is_valid_rfc3339(value: &str) -> bool {
        if !value.is_ascii() || value.trim() != value {
            return false;
        }
        let bytes = value.as_bytes();
        if bytes.len() < 20 {
            return false;
        }
        if bytes[4] != b'-'
            || bytes[7] != b'-'
            || (bytes[10] != b'T' && bytes[10] != b't')
            || bytes[13] != b':'
            || bytes[16] != b':'
        {
            return false;
        }

        let Some(year) = Self::parse_four_digits(&bytes[0..4]) else {
            return false;
        };
        let Some(month) = Self::parse_two_digits(bytes[5], bytes[6]) else {
            return false;
        };
        let Some(day) = Self::parse_two_digits(bytes[8], bytes[9]) else {
            return false;
        };
        let Some(hour) = Self::parse_two_digits(bytes[11], bytes[12]) else {
            return false;
        };
        let Some(minute) = Self::parse_two_digits(bytes[14], bytes[15]) else {
            return false;
        };
        let Some(second) = Self::parse_two_digits(bytes[17], bytes[18]) else {
            return false;
        };

        if !(1..=12).contains(&month)
            || day == 0
            || day > Self::days_in_month(year, month)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return false;
        }

        let mut rest = &bytes[19..];
        if rest.starts_with(b".") {
            let frac_digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
            if frac_digits == 0 {
                return false;
            }
            rest = &rest[1 + frac_digits..];
        }

        match rest {
            [b'Z'] | [b'z'] => true,
            [b'+' | b'-', h1, h2, b':', m1, m2] => {
                let Some(off_h) = Self::parse_two_digits(*h1, *h2) else {
                    return false;
                };
                let Some(off_m) = Self::parse_two_digits(*m1, *m2) else {
                    return false;
                };
                off_h <= 23 && off_m <= 59
            }
            _ => false,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl<'de> Deserialize<'de> for IsoTimestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for IsoTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for IsoTimestamp {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Pinned schema version `"1"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SchemaVersionV1 {
    #[serde(rename = "1")]
    V1,
}

/// Non-empty vector enforcing OpenAPI `minItems: 1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct NonEmptyVec<T>(Vec<T>);

impl<T> NonEmptyVec<T> {
    pub fn try_new(items: Vec<T>) -> Result<Self, ContractValidationError> {
        if items.is_empty() {
            return Err(ContractValidationError::new(
                "items",
                "must contain at least one element (minItems: 1)",
            ));
        }
        Ok(Self(items))
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<T> {
        self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'de, T> Deserialize<'de> for NonEmptyVec<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let items = Vec::<T>::deserialize(deserializer)?;
        Self::try_new(items).map_err(serde::de::Error::custom)
    }
}

impl<T> Deref for NonEmptyVec<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> TryFrom<Vec<T>> for NonEmptyVec<T> {
    type Error = ContractValidationError;

    fn try_from(value: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}
