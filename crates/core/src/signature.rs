//! Reads who signed a Windows plugin, from the digital signature inside the file.
//!
//! This only reads the signer's name. It doesn't check that the signature is genuine, so
//! treat the result as a label and never as proof of where a plugin came from.
//!
//! Signatures are nested blocks, each made of a type, a length and contents (the "DER"
//! format). Ready-made parsers reject many real Windows signatures for small ordering
//! faults, so this walks just the few blocks it needs.

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const INTEGER: u8 = 0x02;
/// The first optional part of a block. Its meaning depends on where it appears.
const PART_0: u8 = 0xA0;
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
const ORGANIZATION: &[u8] = &[0x55, 0x04, 0x0A];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Block<'a> {
    kind: u8,
    body: &'a [u8],
}

/// Splits data into its blocks, stopping at the first that doesn't make sense.
fn blocks(mut data: &[u8]) -> impl Iterator<Item = Block<'_>> {
    std::iter::from_fn(move || {
        let (&kind, rest) = data.split_first()?;
        let (&first, mut rest) = rest.split_first()?;
        let mut length = usize::from(first);
        if first >= 0x80 {
            // The length itself takes up this many bytes.
            let (digits, after) = rest.split_at_checked(usize::from(first & 0x7F))?;
            if digits.is_empty() || digits.len() > 4 {
                return None;
            }
            length = digits.iter().fold(0, |n, d| (n << 8) | usize::from(*d));
            rest = after;
        }
        let (body, after) = rest.split_at_checked(length)?;
        data = after;
        Some(Block { kind, body })
    })
}

fn first(data: &[u8], kind: u8) -> Option<&[u8]> {
    blocks(data).find(|b| b.kind == kind).map(|b| b.body)
}

/// `data` is the signature block of a Windows program, which may have padding at the end.
pub fn signer(data: &[u8]) -> Option<String> {
    let signed = first(first(first(data, SEQUENCE)?, PART_0)?, SEQUENCE)?;
    let certificates = first(signed, PART_0)?;
    // The signers come last. Each names its certificate by who issued it and a number.
    let signers = blocks(signed).filter(|b| b.kind == SET).last()?.body;
    let id = first(first(signers, SEQUENCE)?, SEQUENCE)?;
    let (issuer, number) = (first(id, SEQUENCE)?, first(id, INTEGER)?);

    // Also included are the certificates of whoever vouches for the signer.
    blocks(certificates).filter(|b| b.kind == SEQUENCE).find_map(|certificate| {
        let details = first(certificate.body, SEQUENCE)?;
        // In order: how it's signed, issuer, dates, subject.
        let mut parts = blocks(details).filter(|b| b.kind == SEQUENCE).skip(1);
        let (its_issuer, subject) = (parts.next()?.body, parts.nth(1)?.body);
        if its_issuer != issuer || first(details, INTEGER)? != number {
            return None;
        }
        [ORGANIZATION, COMMON_NAME].iter().find_map(|kind| owner(&part(subject, kind)?))
    })
}

/// Apple's developer certificates are named for what they do and whose they are, such as
/// "Developer ID Application: Example Audio (AB12CD34EF)". Returns only whose it is.
fn owner(name: &str) -> Option<String> {
    let name = name.trim();
    let (purpose, rest) = name.split_once(':').unwrap_or((name, ""));
    if !matches!(purpose.trim(), "Developer ID Application" | "Developer ID Installer" | "Apple Development"
        | "Apple Distribution" | "Mac Developer" | "3rd Party Mac Developer Application"
        | "3rd Party Mac Developer Installer")
    {
        return Some(name.to_string());
    }
    let team = |id: &str| id.len() == 10 && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let rest = rest.trim();
    let owner = match rest.strip_suffix(')').and_then(|r| r.rsplit_once('(')) {
        Some((owner, id)) if team(id) => owner.trim(),
        _ => rest,
    };
    (!owner.is_empty()).then(|| owner.to_string())
}

fn part(name: &[u8], wanted: &[u8]) -> Option<String> {
    blocks(name).flat_map(|set| blocks(set.body)).find_map(|pair| {
        let mut pair = blocks(pair.body);
        if pair.next()?.body != wanted {
            return None;
        }
        let value = pair.next()?;
        let text = match value.kind {
            // Two bytes for each letter.
            0x1E => {
                let units: Vec<u16> =
                    value.body.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                String::from_utf16(&units).ok()?
            }
            _ => std::str::from_utf8(value.body).ok()?.to_string(),
        };
        (!text.trim().is_empty()).then_some(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made for this test: signed by "Example Audio, Inc.", vouched for by another company.
    const SAMPLE: &[u8] = include_bytes!("../tests/data/signature.der");

    #[test]
    fn finds_the_signer_and_not_the_authority() {
        assert_eq!(signer(SAMPLE).as_deref(), Some("Example Audio, Inc."));
        let padded = [SAMPLE, &[0; 7]].concat();
        assert_eq!(signer(&padded).as_deref(), Some("Example Audio, Inc."));
    }

    /// Made for this test, with a name like the ones in Apple's developer certificates.
    #[test]
    fn the_company_comes_before_the_name_of_the_certificate() {
        let apple = include_bytes!("../tests/data/signature-apple.der");
        assert_eq!(signer(apple).as_deref(), Some("Example Audio"));
        // Without a company there's only the certificate's name.
        let name = include_bytes!("../tests/data/signature-name-only.der");
        assert_eq!(signer(name).as_deref(), Some("Example Person"));
    }

    #[test]
    fn the_name_of_the_certificate_is_not_the_company() {
        let named = include_bytes!("../tests/data/signature-apple-name-only.der");
        assert_eq!(signer(named).as_deref(), Some("Example Audio"));
        for (name, wanted) in [
            ("Developer ID Application: Example Audio", Some("Example Audio")),
            ("Developer ID Application: Example (Audio) (AB12CD34EF)", Some("Example (Audio)")),
            ("Developer ID Installer: Example (Audio)", Some("Example (Audio)")),
            ("Developer ID Application", None),
            ("Developer ID Application: (AB12CD34EF)", None),
            ("Studio: Example (AB12CD34EF)", Some("Studio: Example (AB12CD34EF)")),
        ] {
            assert_eq!(owner(name).as_deref(), wanted, "{name}");
        }
    }

    #[test]
    fn damaged_signatures_are_harmless() {
        for cut in [0, 1, 4, 50, SAMPLE.len() / 2, SAMPLE.len() - 1] {
            assert_eq!(signer(&SAMPLE[..cut]), None);
        }
    }
}
