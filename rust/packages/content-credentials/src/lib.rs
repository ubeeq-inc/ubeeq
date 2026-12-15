//! Bounded content-credential marker inspection, compatible with the
//! processing package. No manifest, signature or trust validation occurs.
//! Arbitrary file text can cause a hit. Never treat it as provenance,
//! proof of AI involvement, or an authorization decision.
use serde::Serialize;

pub const MAX_INSPECTED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verification {
    #[serde(rename = "not_performed")]
    NotPerformed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Candidate {
    #[serde(rename = "ai-generated")]
    Generated,
    #[serde(rename = "ai-assisted")]
    Assisted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Evidence {
    #[serde(rename = "c2pa:credential-marker")]
    Credential,
    #[serde(rename = "c2pa:generative-marker")]
    Generative,
    #[serde(rename = "c2pa:ai-assisted-marker")]
    Assisted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection<'a> {
    pub present: bool,
    pub verification: Verification,
    pub inspected_bytes: usize,
    pub truncated: bool,
    pub inspected_at: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_assertion: Option<Candidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

fn suffix(input: &[u8]) -> &[u8] {
    match input {
        [b'_' | b' ' | b'-', rest @ ..] => rest,
        _ => input,
    }
}

/// Match the retained Latin-1 text search over the first 2 MiB. The caller
/// supplies its observation timestamp so an idempotent replay can keep it.
pub fn inspect<'a>(bytes: &[u8], inspected_at: &'a str) -> Inspection<'a> {
    let inspected_bytes = bytes.len().min(MAX_INSPECTED_BYTES);
    // All marker characters are ASCII except the Latin-1 middle dot.
    // Preserve this byte as-is, including when the source is not UTF-8.
    let lower = bytes[..inspected_bytes].to_ascii_lowercase();
    let (mut present, mut generated, mut assisted) = (false, false, false);
    for (i, b) in lower.iter().enumerate() {
        let tail = &lower[i..];
        match b {
            b'c' => {
                present |= tail.starts_with(b"c2pa") || tail.starts_with(b"content credentials")
            }
            b'j' => present |= tail.starts_with(b"jumbf"),
            b't' => generated |= tail.starts_with(b"trainedalgorithmicmedia"),
            b'a' if tail.starts_with(b"ai") => {
                let s = suffix(&tail[2..]);
                generated |= s.starts_with(b"generated") || s.starts_with(b"created");
                assisted |= s.starts_with(b"assisted")
                    || s.starts_with(b"assistance")
                    || s.starts_with(b"edit");
            }
            b'g' if tail.starts_with(b"generative") => {
                generated |= suffix(&tail[b"generative".len()..]).starts_with(b"ai");
                assisted |= tail.starts_with(b"generative fill");
            }
            b's' => generated |= tail.starts_with(b"stable diffusion"),
            b'm' => generated |= tail.starts_with(b"midjourney"),
            b'd' => generated |= tail.starts_with(b"dalle") || tail.starts_with(b"dall\xb7"),
            _ => {}
        }
        if present && generated {
            break;
        }
    }
    let (evidence, candidate_assertion) = if !present {
        (None, None)
    } else if generated {
        (Some(Evidence::Generative), Some(Candidate::Generated))
    } else if assisted {
        (Some(Evidence::Assisted), Some(Candidate::Assisted))
    } else {
        (Some(Evidence::Credential), None)
    };
    Inspection {
        present,
        verification: Verification::NotPerformed,
        inspected_bytes,
        truncated: bytes.len() > inspected_bytes,
        inspected_at,
        candidate_assertion,
        evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_credential_means_no_candidate() {
        let v = inspect(b"midjourney AI-generated and AI-assisted", "t");
        assert_eq!(
            serde_json::to_value(v).unwrap(),
            serde_json::json!({
                "present":false,"inspectedBytes":39,"truncated":false,"inspectedAt":"t","verification":"not_performed"
            })
        );
    }
    #[test]
    fn generic_edit_is_not_an_ai_candidate() {
        let result = inspect(b"C2PA.edited c2pa.created", "t");
        assert_eq!(result.evidence, Some(Evidence::Credential));
        assert_eq!(result.candidate_assertion, None);
        assert_eq!(result.verification, Verification::NotPerformed);
    }
    #[test]
    fn presence_and_candidates_can_overlap_and_arrive_in_either_order() {
        for b in [
            b"C2PAi-Edit".as_slice(),
            b"AI assistance before JUMBF",
            b"content credentials generative fill",
        ] {
            assert_eq!(
                inspect(b, "t").candidate_assertion,
                Some(Candidate::Assisted)
            );
        }
        for b in [
            b"ai-edit JUMBF dall\xb7".as_slice(),
            b"content credentials \xffTrainedAlgorithmicMedia",
            b"generative_ai C2PA",
        ] {
            assert_eq!(
                inspect(b, "t").candidate_assertion,
                Some(Candidate::Generated)
            );
        }
    }
    #[test]
    fn limit_applies_to_whole_markers_and_reports_real_truncation() {
        let mut bytes = vec![0; MAX_INSPECTED_BYTES - 3];
        bytes.extend_from_slice(b"c2pa");
        let result = inspect(&bytes, "t");
        assert!(result.truncated && !result.present);
        assert_eq!(result.inspected_bytes, MAX_INSPECTED_BYTES);
        bytes.remove(0);
        let result = inspect(&bytes, "t");
        assert!(result.present && !result.truncated);
    }
}
