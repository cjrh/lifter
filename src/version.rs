//! Version parsing and comparison for software release strings.
//!
//! `lifter` scrapes version strings from many different ecosystems — bare SemVer
//! (`16.0.0`), `v`-prefixed tags (`v0.14.9`, `v.1.2.3`), two-part versions
//! (`v0.9`), project-prefixed tags (`jq-1.8.2`, `Audacity-4.0.2`,
//! `artcraft-v0.41.1`, `pkg@1.2.3`, `redbean-2.2.com`), CalVer (`2026.12.06`,
//! `25.07.1`), date-time-hash tags (`20240203-110809-5046fc22`), pre-releases
//! (`v0.1.0-alpha.5`, `v0.4.0-beta.3`, `v0.7.0-pre.2`, `1.0.0rc1`, `1.0.0~rc1`),
//! post-releases and patch suffixes (`1.1.1a`, `9.0p1`, `1.0.0.post1`),
//! annotated labels (`1.17.3 (latest)`, `build42 (2026-01-03)`), and opaque
//! tags (`First release`, `stable`, `weekly`, git commit hashes like `0df1234`).
//!
//! Lexicographical string comparison breaks on multi-digit components (e.g.
//! `"1.17.3" < "1.3.4"` and `"v0.10.0" < "v0.9.0"`). This module parses release
//! strings into a canonical [`Version`] whose [`Ord`] compares numeric
//! components as arbitrary-precision unsigned integers and follows SemVer 2.0.0
//! §11 pre-release precedence (dot-identifier boundaries, case-sensitive ASCII
//! text, and every hyphenated suffix sorting before the final release), with one
//! deliberate pragmatic deviation: embedded digit runs inside alphanumeric
//! identifiers are compared numerically (`rc2 < rc10`, `alpha-2 < alpha-10`,
//! with leading-zero tie-breaking `rc01 < rc1`) so real-world projects that
//! release `rc1..rc9..rc10` without dots do not stall at `rc9`.

use std::cmp::Ordering;

/// Compare two raw version strings using [`Version`]'s total order.
pub fn compare(a: &str, b: &str) -> Ordering {
    Version::parse(a).cmp(&Version::parse(b))
}

/// Outcome of comparing a remote (`found`) version against an installed
/// (`existing`) version to decide whether `lifter` should download an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionCheck {
    /// Remote version is older (or empty while an existing version is installed).
    Older,
    /// Remote and installed versions are equivalent; caller should check commit
    /// disambiguation if configured.
    Same,
    /// Remote version is newer, or switched to a different non-empty tag format.
    Newer,
}

/// Decide whether `found` should replace `existing`.
///
/// Uses [`Version`]'s structured ordering when both sides parse to the same
/// representation. When switching between a numeric version and a non-empty
/// opaque tag (e.g. `v1.2.3` -> `weekly` or `First release` -> `v0.1.0`),
/// accepts the update so tag-scheme changes do not stall updates; an empty
/// remote string never replaces an installed version.
pub fn check_update(found: &str, existing: &str) -> VersionCheck {
    match (Version::parse(found), Version::parse(existing)) {
        (Version::Parsed(f), Version::Parsed(e)) => match f.cmp(&e) {
            Ordering::Less => VersionCheck::Older,
            Ordering::Equal => VersionCheck::Same,
            Ordering::Greater => VersionCheck::Newer,
        },
        (Version::Opaque(f), Version::Opaque(e)) => match f.cmp(&e) {
            Ordering::Less => VersionCheck::Older,
            Ordering::Equal => VersionCheck::Same,
            Ordering::Greater => VersionCheck::Newer,
        },
        (Version::Parsed(_), Version::Opaque(_)) => VersionCheck::Newer,
        (Version::Opaque(f), Version::Parsed(_)) => {
            if f.is_empty() {
                VersionCheck::Older
            } else {
                VersionCheck::Newer
            }
        }
    }
}

/// Canonical, totally ordered representation of a scraped version string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// A version string with no extractable numeric version core
    /// (e.g. `"First release"`, `"stable"`, `"weekly"`, `"0df1234"`, `""`).
    /// Sorts before any [`Version::Parsed`].
    Opaque(String),
    /// A structured version with a normalized numeric core and a
    /// pre/final/post release qualifier.
    Parsed(ParsedVersion),
}

/// A parsed numeric version core and its release qualifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVersion {
    /// Normalized dot-separated numeric components: leading zeros stripped from
    /// each component and trailing zero components dropped (so `1.2 == 1.2.0`
    /// and `0.0.0` has an empty `core`).
    core: Vec<NumericPart>,
    /// Pre-release, final release, or post-release qualifier.
    qualifier: ReleaseQualifier,
}

/// A canonicalized unsigned decimal integer (leading zeros stripped; `""` means 0).
/// Ordered numerically without fixed-width integer overflow.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NumericPart(String);

impl NumericPart {
    fn from_digits(digits: &str) -> Self {
        debug_assert!(!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        Self(digits.trim_start_matches('0').to_string())
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
}

impl Ord for NumericPart {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for NumericPart {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Ordering between pre-release, final release, and post-release qualifiers for
/// the same numeric core: `Pre(_) < Final < Post(_)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ReleaseQualifier {
    Pre(Vec<PreIdent>),
    Final,
    Post(Vec<PreIdent>),
}

/// One dot-separated identifier within a pre-release or post-release qualifier.
/// Per SemVer 2.0.0 §11.4.3, purely numeric identifiers sort before non-numeric
/// identifiers, and hyphens remain part of the identifier rather than splitting
/// it (so `1.2.3-alpha.1 < 1.2.3-alpha-1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PreIdent {
    Numeric(NumericPart),
    Alnum(Vec<AlnumPart>),
}

/// One segment inside a non-numeric pre-release or post-release identifier.
/// Ordering `Punct < Num < Text` aligns with ASCII (`'-'` < `'0'` < `'A'`/`'a'`)
/// while comparing embedded digit runs numerically (`rc2 < rc10`,
/// `alpha-2 < alpha-10`) and preserving case-sensitive ASCII order for letters
/// (`1.2.3-Build < 1.2.3-build`) and leading-zero ties (`1.2.3-rc01 < 1.2.3-rc1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AlnumPart {
    Punct(char),
    Num(AlnumNum),
    Text(String),
}

/// Digit run inside an alphanumeric pre/post-release identifier.
/// Compares numerically first (`rc2 < rc10`), breaking equal-value ties so more
/// leading zeros sort earlier (`rc01 < rc1`, matching ASCII `'0' < '1'`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct AlnumNum {
    value: NumericPart,
    leading_zeros: usize,
}

impl AlnumNum {
    fn from_digits(digits: &str) -> Self {
        let value = NumericPart::from_digits(digits);
        let leading_zeros = digits.len() - value.0.len();
        Self {
            value,
            leading_zeros,
        }
    }
}

impl Ord for AlnumNum {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value
            .cmp(&other.value)
            .then_with(|| other.leading_zeros.cmp(&self.leading_zeros))
    }
}

impl PartialOrd for AlnumNum {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| self.qualifier.cmp(&other.qualifier))
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Version::Opaque(a), Version::Opaque(b)) => a.cmp(b),
            (Version::Opaque(_), Version::Parsed(_)) => Ordering::Less,
            (Version::Parsed(_), Version::Opaque(_)) => Ordering::Greater,
            (Version::Parsed(a), Version::Parsed(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Specificity rank of a version candidate extracted from a whitespace token.
/// Higher tiers override earlier lower-tier tokens (e.g. `v1.2.3` beats `64-bit`
/// in `64-bit v1.2.3`), while ties keep the leftmost token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CandidateTier {
    /// Bare non-dotted integer with a non-numeric suffix (e.g. `64-bit`, `64bit`).
    DescriptiveLabel,
    /// Bare integer without a text suffix (e.g. `2`, `2024-01-09`, `20240203-110809-5046fc22`).
    BareNumber,
    /// Dotted numeric core (`1.2.3`, `jq-1.8.2`) or known prefix (`build41`, `r25`, `v2`).
    Explicit,
    /// Known version prefix followed by a dotted numeric core (`v1.2.3`, `ver1.2.3`).
    ExplicitDotted,
}

impl Version {
    /// Parse a raw version string into a canonical [`Version`].
    pub fn parse(raw: &str) -> Self {
        let s = raw.trim();
        let mut best: Option<(CandidateTier, ParsedVersion)> = None;
        let mut paren_depth: usize = 0;
        let mut bracket_depth: usize = 0;

        // Inspect whitespace-separated tokens left-to-right, preferring explicit
        // version tokens over descriptive numeric labels (e.g. `64-bit v1.2.3`)
        // while keeping earlier non-label versions ahead of trailing annotations
        // (including multi-word annotations like `1.2.3 (built with v10.0.0)`).
        for token in s.split_whitespace() {
            let started_in_annotation = paren_depth > 0 || bracket_depth > 0;
            if let Some(found) = find_version_start_in_token(token) {
                let (mut core, after_core) = parse_numeric_core(&token[found.start..]);
                let is_dotted = core.len() >= 2;
                while core.last().is_some_and(NumericPart::is_zero) {
                    core.pop();
                }
                let qualifier = parse_qualifier(after_core);
                let tier = classify_tier(is_dotted, found.has_known_prefix, &qualifier);
                let parsed = ParsedVersion { core, qualifier };
                let in_annotation = started_in_annotation || found.is_wrapped;

                let should_replace = match &best {
                    None => true,
                    Some((best_tier, _)) => {
                        if in_annotation && *best_tier >= CandidateTier::BareNumber {
                            false
                        } else {
                            tier > *best_tier
                        }
                    }
                };
                if should_replace {
                    best = Some((tier, parsed));
                }
            }

            for b in token.bytes() {
                match b {
                    b'(' => paren_depth += 1,
                    b')' => paren_depth = paren_depth.saturating_sub(1),
                    b'[' => bracket_depth += 1,
                    b']' => bracket_depth = bracket_depth.saturating_sub(1),
                    _ => {}
                }
            }
        }

        match best {
            Some((_, parsed)) => Version::Parsed(parsed),
            None => Version::Opaque(s.to_string()),
        }
    }
}

fn classify_tier(
    is_dotted: bool,
    has_known_prefix: bool,
    qualifier: &ReleaseQualifier,
) -> CandidateTier {
    if has_known_prefix && is_dotted {
        CandidateTier::ExplicitDotted
    } else if is_dotted || has_known_prefix {
        CandidateTier::Explicit
    } else {
        let numeric_or_final = match qualifier {
            ReleaseQualifier::Final => true,
            ReleaseQualifier::Pre(idents) | ReleaseQualifier::Post(idents) => {
                starts_with_number(idents)
            }
        };
        if numeric_or_final {
            CandidateTier::BareNumber
        } else {
            CandidateTier::DescriptiveLabel
        }
    }
}

fn is_prefix_sep(b: u8) -> bool {
    matches!(b, b'-' | b'_' | b'/' | b':' | b'@')
}

fn is_wrapper_open(b: u8) -> bool {
    matches!(b, b'(' | b'[')
}

fn is_known_version_prefix(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "v" | "r" | "rev" | "rel" | "release" | "ver" | "version" | "build"
    )
}

/// True if `chunk` looks like a git commit hash (7+ ASCII hex characters
/// containing both digits and hex letters `a-f`/`A-F`, e.g. `0df1234`,
/// `a123456`, 40-char SHA-1). Keeps digit-leading hashes opaque alongside
/// letter-leading ones so updates like `0df1234` -> `a123456` are not skipped.
fn is_hex_hash(chunk: &str) -> bool {
    chunk.len() >= 7
        && chunk.bytes().all(|b| b.is_ascii_hexdigit())
        && chunk.bytes().any(|b| b.is_ascii_digit())
        && chunk.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Slice from `i` up to the next separator/delimiter within a single token.
fn chunk_from(s: &str, i: usize) -> &str {
    let rest = &s[i..];
    match rest.find(['-', '_', '/', '+', '(', ')', '[', ']', ',', ';']) {
        Some(end) => &rest[..end],
        None => rest,
    }
}

/// True if `s[i..]` begins with a dotted numeric sequence (`N.M`).
fn starts_dotted_number(s: &str, i: usize) -> bool {
    let bytes = s.as_bytes();
    let mut pos = i;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    pos > i && pos + 1 < bytes.len() && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit()
}

#[derive(Debug, Clone, Copy)]
struct VersionMatch {
    start: usize,
    has_known_prefix: bool,
    is_wrapped: bool,
}

/// Find the byte offset of the first ASCII digit that starts a version core
/// within a single whitespace-delimited token.
///
/// If the token contains a mid-token parenthetical/bracketed annotation (e.g.
/// `build41(2026-01-03)`), search the head before `(`/`[` first so digits
/// inside the annotation cannot shadow an attached version in the head.
fn find_version_start_in_token(token: &str) -> Option<VersionMatch> {
    if token
        .as_bytes()
        .first()
        .is_some_and(|&b| is_wrapper_open(b))
    {
        return find_version_start_in_slice(&token[1..]).map(|(i, has_known_prefix)| {
            VersionMatch {
                start: 1 + i,
                has_known_prefix,
                is_wrapped: true,
            }
        });
    }

    if let Some(annot_start) = token.find(['(', '[']) {
        if let Some((i, has_known_prefix)) = find_version_start_in_slice(&token[..annot_start]) {
            return Some(VersionMatch {
                start: i,
                has_known_prefix,
                is_wrapped: false,
            });
        }
        return find_version_start_in_slice(&token[annot_start + 1..]).map(
            |(i, has_known_prefix)| VersionMatch {
                start: annot_start + 1 + i,
                has_known_prefix,
                is_wrapped: true,
            },
        );
    }

    find_version_start_in_slice(token).map(|(start, has_known_prefix)| VersionMatch {
        start,
        has_known_prefix,
        is_wrapped: false,
    })
}

/// Locate the version core inside a single annotation-free slice, returning
/// `(byte_offset, has_known_prefix)`.
///
/// Pass 1 scans left-to-right for any digit run at a strict boundary:
/// - start of slice (`1.17.3`, `2026.12.06`)
/// - after a known version prefix (`v`, `r`, `rev`, `rel`, `release`, `ver`,
///   `version`, `build`, with optional `.`, e.g. `v0.14.9`, `v.1.2.3`,
///   `build42-1`, `ver1.2.3-1`, `tool-build42-1`, `artcraft-v0.41.1`)
/// - immediately after a prefix separator (`jq-1.8.2`, `pkg@1.2.3`, `k3d-v5.9.0`)
///
/// Checking known version prefixes in the same left-to-right pass ensures an
/// attached version like `build42-1` or `ver1.2.3-1` is recognized before its
/// trailing `-1` suffix.
///
/// Pass 2 falls back to an arbitrary alphabetic prefix followed by a dotted
/// version (`jq1.8.2`, `openssl1.1.1k`) when Pass 1 finds nothing — or when
/// Pass 1 only matched a bare non-dotted suffix after such a prefix
/// (`jq1.8.2-1`), while still letting `ubuntu22.04-v1.9.0` match `1.9.0`.
fn find_version_start_in_slice(s: &str) -> Option<(usize, bool)> {
    let bytes = s.as_bytes();

    for i in 0..bytes.len() {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_digit()) {
            continue;
        }
        if is_hex_hash(chunk_from(s, i)) {
            continue;
        }

        if i == 0 {
            return Some((0, false));
        }

        let token_start = bytes[..i]
            .iter()
            .rposition(|&b| is_prefix_sep(b))
            .map_or(0, |sep| sep + 1);
        let raw_prefix = &s[token_start..i];
        let prefix = raw_prefix.strip_suffix('.').unwrap_or(raw_prefix);
        if is_known_version_prefix(prefix) {
            return Some((i, true));
        }

        if is_prefix_sep(bytes[i - 1]) {
            // If this separator only introduces a bare non-dotted suffix like
            // `-1` in `jq1.8.2-1`, prefer an earlier dotted alphabetic prefix.
            if !starts_dotted_number(s, i) {
                if let Some(earlier) = find_dotted_alpha_prefix(&s[..i]) {
                    return Some((earlier, false));
                }
            }
            return Some((i, false));
        }
    }

    find_dotted_alpha_prefix(s).map(|i| (i, false))
}

/// Find a dotted numeric core (`N.M`) immediately following an alphabetic token
/// (e.g. `jq1.8.2`, `openssl1.1.1k`). Requires a dotted core so hex commit
/// hashes like `a1b2c3d` remain opaque.
fn find_dotted_alpha_prefix(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    for i in 1..bytes.len() {
        if !bytes[i].is_ascii_digit() || bytes[i - 1].is_ascii_digit() {
            continue;
        }
        if is_hex_hash(chunk_from(s, i)) {
            continue;
        }
        let token_start = bytes[..i]
            .iter()
            .rposition(|&b| is_prefix_sep(b))
            .map_or(0, |sep| sep + 1);
        let raw_prefix = &s[token_start..i];
        let prefix = raw_prefix.strip_suffix('.').unwrap_or(raw_prefix);
        if !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_alphabetic())
            && starts_dotted_number(s, i)
        {
            return Some(i);
        }
    }
    None
}

/// Parse a dot-separated sequence of ASCII digit runs starting at `s[0]`,
/// returning the parsed numeric parts and the unconsumed tail slice.
fn parse_numeric_core(s: &str) -> (Vec<NumericPart>, &str) {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut pos = 0;

    loop {
        let num_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        parts.push(NumericPart::from_digits(&s[num_start..pos]));

        if pos + 1 < bytes.len() && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
            pos += 1;
        } else {
            break;
        }
    }

    (parts, &s[pos..])
}

/// Classify the slice following the numeric core into a [`ReleaseQualifier`].
fn parse_qualifier(after_core: &str) -> ReleaseQualifier {
    // Strip trailing annotations like `(2026-01-03)` / `(latest)`, closing
    // delimiters from wrapped versions like `(1.2.3)` or `[v1.2.3]`, and SemVer
    // build metadata (`+build.123`), none of which affects precedence.
    let tail = match after_core
        .find(|c: char| c.is_whitespace() || matches!(c, '+' | '(' | ')' | '[' | ']' | ',' | ';'))
    {
        Some(idx) => &after_core[..idx],
        None => after_core,
    };

    if tail.is_empty() {
        return ReleaseQualifier::Final;
    }

    // Per SemVer 2.0.0 §9 & §11, every non-empty hyphenated suffix (including
    // `-stable` and `-post.1`) is a pre-release with lower precedence than the
    // final release; Debian `~` follows the same pre-release rule.
    if let Some(rest) = tail.strip_prefix('-').or_else(|| tail.strip_prefix('~')) {
        let idents = tokenize_pre_idents(rest);
        return if idents.is_empty() {
            ReleaseQualifier::Final
        } else {
            ReleaseQualifier::Pre(idents)
        };
    }

    if let Some(rest) = tail.strip_prefix('.') {
        let idents = tokenize_pre_idents(rest);
        return if starts_with_prerelease_keyword(&idents) {
            ReleaseQualifier::Pre(idents)
        } else if starts_with_post_keyword(&idents) {
            ReleaseQualifier::Post(idents)
        } else {
            // Non-version dot suffix such as `.com` in `redbean-2.2.com` or `.Final`.
            ReleaseQualifier::Final
        };
    }

    if let Some(rest) = tail.strip_prefix('_') {
        let idents = tokenize_pre_idents(rest);
        return if starts_with_prerelease_keyword(&idents) {
            ReleaseQualifier::Pre(idents)
        } else if starts_with_number(&idents) || starts_with_post_keyword(&idents) {
            ReleaseQualifier::Post(idents)
        } else {
            ReleaseQualifier::Final
        };
    }

    // Directly attached suffix with no separator (e.g. `1.0.0rc1`, `1.0.0a1`,
    // `1.1.1a`, `9.0p1`, `1.0.0post1`).
    let idents = tokenize_pre_idents(tail);
    if idents.is_empty() {
        ReleaseQualifier::Final
    } else if starts_with_prerelease_keyword(&idents) {
        ReleaseQualifier::Pre(idents)
    } else {
        ReleaseQualifier::Post(idents)
    }
}

/// Split a qualifier tail into SemVer dot-separated identifiers. Hyphens remain
/// inside their identifier (preserving `alpha.1 < alpha-1`) while embedded
/// digit runs are parsed numerically (`alpha-2 < alpha-10`, `rc2 < rc10`).
fn tokenize_pre_idents(s: &str) -> Vec<PreIdent> {
    s.split('.')
        .filter(|seg| !seg.is_empty())
        .map(parse_pre_ident)
        .collect()
}

fn parse_pre_ident(seg: &str) -> PreIdent {
    if seg.bytes().all(|b| b.is_ascii_digit()) {
        return PreIdent::Numeric(NumericPart::from_digits(seg));
    }

    let mut parts = Vec::new();
    let mut chars = seg.char_indices().peekable();
    while let Some(&(start, ch)) = chars.peek() {
        if ch.is_ascii_digit() {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_ascii_digit() {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            parts.push(AlnumPart::Num(AlnumNum::from_digits(&seg[start..end])));
        } else if matches!(ch, '-' | '_' | '~' | '/') {
            parts.push(AlnumPart::Punct(ch));
            chars.next();
        } else {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_ascii_digit() || matches!(next_ch, '-' | '_' | '~' | '/') {
                    break;
                }
                end = idx + next_ch.len_utf8();
                chars.next();
            }
            parts.push(AlnumPart::Text(seg[start..end].to_string()));
        }
    }
    PreIdent::Alnum(parts)
}

fn starts_with_prerelease_keyword(idents: &[PreIdent]) -> bool {
    let Some(PreIdent::Alnum(parts)) = idents.first() else {
        return false;
    };
    let Some(AlnumPart::Text(word)) = parts.first() else {
        return false;
    };
    match word.to_ascii_lowercase().as_str() {
        "alpha" | "beta" | "rc" | "pre" | "preview" | "dev" | "nightly" | "canary" | "snapshot"
        | "milestone" => true,
        // Single-letter `a` / `b` / `c` / `m` is a pre-release only when followed
        // by a number (PEP 440 `1.0.0a1`, `1.0.0b2`, `1.0.0c1`; milestone `3.4.0.M1`).
        // Bare `1.1.1a` / `1.1.1b` / `1.1.1c` / `1.1.1m` stays a patch letter (`Post`).
        "a" | "b" | "c" | "m" => {
            matches!(parts.get(1), Some(AlnumPart::Num(_)))
                || (parts.len() == 1 && matches!(idents.get(1), Some(PreIdent::Numeric(_))))
        }
        _ => false,
    }
}

fn starts_with_post_keyword(idents: &[PreIdent]) -> bool {
    matches!(
        idents.first(),
        Some(PreIdent::Alnum(parts)) if matches!(parts.first(), Some(AlnumPart::Text(word)) if word.eq_ignore_ascii_case("post"))
    )
}

fn starts_with_number(idents: &[PreIdent]) -> bool {
    match idents.first() {
        Some(PreIdent::Numeric(_)) => true,
        Some(PreIdent::Alnum(parts)) => matches!(parts.first(), Some(AlnumPart::Num(_))),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terraform_multi_digit_minor_and_latest_annotation() {
        assert_eq!(compare("1.17.3", "1.3.4"), Ordering::Greater);
        assert_eq!(compare("1.3.4", "1.17.3"), Ordering::Less);
        assert_eq!(compare("1.17.3 (latest)", "1.3.4"), Ordering::Greater);
        assert_eq!(compare("1.3.4", "1.17.3 (latest)"), Ordering::Less);
        assert_eq!(compare("1.17.3 (latest)", "1.17.3"), Ordering::Equal);
        assert_eq!(
            compare("1.17.3 (latest)", "1.17.3 (latest)"),
            Ordering::Equal
        );
        assert_eq!(
            compare("1.17.4 (latest)", "1.17.3 (latest)"),
            Ordering::Greater
        );
        assert_eq!(
            compare("1.17.3-rc1 (latest)", "1.17.3 (latest)"),
            Ordering::Less
        );
    }

    #[test]
    fn multi_digit_rollovers_across_every_component_position() {
        for (older, newer) in [
            // Single-component integers
            ("0", "1"),
            ("1", "2"),
            ("2", "10"),
            ("9", "10"),
            ("99", "100"),
            // Major rollover
            ("9.0.0", "10.0.0"),
            ("v9.0.0", "v10.0.0"),
            ("9.99.99", "10.0.0"),
            // Minor rollover
            ("0.9", "0.10"),
            ("v0.9", "v0.10"),
            ("0.9.0", "0.10.0"),
            ("v0.9.2", "v0.10.0"),
            ("v1.9.1", "v1.10.0"),
            ("v1.9.14", "v1.10.0"),
            ("1.3.4", "1.17.3"),
            ("1.99.0", "1.100.0"),
            // Patch rollover
            ("0.0.9", "0.0.10"),
            ("1.2.9", "1.2.10"),
            ("1.2.99", "1.2.100"),
            // 4-part and 5-part versions
            ("1.2.3.4", "1.2.3.10"),
            ("1.2.3.9", "1.2.3.10"),
            ("1.2.3.4.9", "1.2.3.4.10"),
            ("1.2", "1.2.0.1"),
            // Zero sentinel upgrades
            ("0.0.0", "0.0.1"),
            ("0.0.0", "0.0.0.1"),
            ("0.0.0", "v0.1.0-alpha.5"),
            // Leading zeros in numeric components
            ("00.09", "00.10"),
            ("01.02.09", "01.02.10"),
        ] {
            assert_eq!(
                compare(older, newer),
                Ordering::Less,
                "expected {older} < {newer}"
            );
            assert_eq!(
                compare(newer, older),
                Ordering::Greater,
                "expected {newer} > {older}"
            );
        }
    }

    #[test]
    fn equivalent_representations_compare_equal() {
        for (a, b) in [
            // Trailing zero normalization
            ("0", "0.0.0"),
            ("0.0.0", "0.0.0.0"),
            ("0.0.0", "v0.0.0"),
            ("1", "1.0.0"),
            ("1.2", "1.2.0"),
            ("1.2.0", "1.2.0.0"),
            ("v0.9", "v0.9.0"),
            ("1.2.0-alpha.1", "1.2-alpha.1"),
            ("1.2.3.0-rc.1", "1.2.3-rc.1"),
            // Leading zero normalization
            ("01.02.03", "1.2.3"),
            ("2026.01.05", "2026.1.5"),
            ("2026.12.06", "2026.12.6"),
            ("25.07.1", "25.7.1"),
            ("v1.0.0-alpha.01", "v1.0.0-alpha.1"),
            // Prefix variations
            ("v1.2.3", "1.2.3"),
            ("V1.2.3", "v1.2.3"),
            ("v.1.2.3", "v1.2.3"),
            ("V.1.2.3", "1.2.3"),
            ("v-1.2.3", "1.2.3"),
            ("ver1.2.3", "1.2.3"),
            ("ver.1.2.3", "1.2.3"),
            ("version 1.2.3", "1.2.3"),
            ("version:1.2.3", "1.2.3"),
            ("rel1.2.3", "1.2.3"),
            ("release-1.2.3", "1.2.3"),
            ("release/v1.2.3", "1.2.3"),
            ("jq-1.8.2", "1.8.2"),
            ("jq1.8.2", "1.8.2"),
            ("artcraft-v0.41.1", "v0.41.1"),
            ("Audacity-4.0.2", "4.0.2"),
            ("pkg@1.2.3", "1.2.3"),
            ("@scope/pkg@v1.2.3", "1.2.3"),
            ("(1.2.3)", "1.2.3"),
            ("(v1.2.3)", "1.2.3"),
            ("[v1.2.3]", "1.2.3"),
            ("  v1.2.3 \n", "1.2.3"),
            // Build metadata, annotations, and non-version dot suffixes
            ("redbean-2.2.com", "2.2"),
            ("tool-1.2.3.exe", "1.2.3"),
            ("app-1.2.3.AppImage", "1.2.3"),
            ("1.2.3+build.1", "1.2.3+build.2"),
            ("1.2.3+build.1", "1.2.3"),
            ("1.2.3+20130313144700", "1.2.3"),
            ("1.2.3-rc.1+sha.aaa", "1.2.3-rc.1+sha.bbb"),
            ("1.2.3 (latest)", "1.2.3"),
            ("1.2.3(latest)", "1.2.3"),
            ("1.2.3\t(latest)", "1.2.3"),
            ("1.2.3 - 2026-01-01", "1.2.3"),
            ("1.2.3, released today", "1.2.3"),
            ("1.2.3-", "1.2.3"),
            ("1.2.3.", "1.2.3"),
            ("1.2.3+", "1.2.3"),
            ("1.2.3~", "1.2.3"),
            ("1.2.3.Final", "1.2.3"),
            ("1.2.3.GA", "1.2.3"),
            // Equivalent pre-release and post-release spellings (same identifier boundaries and case)
            ("1.0.0.rc.1", "1.0.0-rc.1"),
            ("1.0.0~rc.1", "1.0.0-rc.1"),
            ("(1.0.0-rc.1)", "1.0.0-rc.1"),
            ("1.0.0rc1", "1.0.0-rc1"),
            ("1.0.0.rc1", "1.0.0-rc1"),
            ("1.0.0~rc1", "1.0.0-rc1"),
            ("1.0.0_rc1", "1.0.0-rc1"),
            ("1.0.0post1", "1.0.0.post1"),
        ] {
            assert_eq!(compare(a, b), Ordering::Equal, "expected {a} == {b}");
            assert_eq!(compare(b, a), Ordering::Equal, "expected {b} == {a}");
        }
    }

    #[test]
    fn prefixed_wrapped_and_suffixed_versions_compare_properly() {
        for (older, newer) in [
            ("jq-1.8.2", "jq-1.10.0"),
            ("jq1.8.2", "jq1.10.0"),
            ("jq1.8.2-1", "jq1.8.3-1"),
            ("Audacity-4.0.2", "Audacity-4.0.10"),
            ("artcraft-v0.41.1", "artcraft-v0.100.0"),
            ("redbean-2.2.com", "redbean-2.10.com"),
            // Digits embedded inside project/platform prefixes are skipped
            ("k3d-v5.9.0", "k3d-v5.10.0"),
            ("k3d v5.9.0", "k3d v5.10.0"),
            ("s3cmd-2.4.0", "s3cmd-2.10.0"),
            ("s3cmd 2.4.0", "s3cmd 2.10.0"),
            ("b3sum-1.5.0", "b3sum-1.10.0"),
            ("ipv6-1.2.3", "ipv6-1.10.0"),
            ("http2-v1.9.0", "http2-v1.10.0"),
            ("win64-1.9.0", "win64-1.10.0"),
            ("ubuntu22.04-v1.9.0", "ubuntu22.04-v1.10.0"),
            ("ubuntu22.04-1.9.0", "ubuntu22.04-1.10.0"),
            ("net8.0-v1.9.0", "net8.0-v1.10.0"),
            // Path, underscore, npm, colon, space, bracket, dot-v prefixes
            ("cli/v2.9.0", "cli/v2.10.0"),
            ("tool_0.9.0", "tool_0.10.0"),
            ("pkg@1.9.0", "pkg@1.10.0"),
            ("@scope/pkg@v1.9.0", "@scope/pkg@v1.10.0"),
            ("tool:v0.9.0", "tool:v0.10.0"),
            ("Release 2.0", "Release 10.0"),
            ("Release 2 (2026-01-03)", "Release 3 (2026-01-03)"),
            ("Version 1.9.0 (latest)", "Version 1.10.0 (latest)"),
            // Leading descriptive numeric labels yield to the actual version token
            ("64-bit v1.2.3", "64-bit v1.2.4"),
            ("64-bit 1.2.3", "64-bit 1.2.4"),
            ("64bit v1.2.3", "64bit v1.2.4"),
            ("64-bit build41", "64-bit build42"),
            ("64-bit (v1.2.3)", "64-bit (v1.2.4)"),
            ("Ubuntu 22.04 v1.2.3", "Ubuntu 22.04 v1.2.4"),
            ("(Linux 64-bit) v1.2.3", "(Linux 64-bit) v1.2.4"),
            ("(Ubuntu 22.04) v1.2.3", "(Ubuntu 22.04) v1.2.4"),
            ("1.2.3 build42", "1.2.4 build1"),
            // Multi-word parenthesized/bracketed annotations never override the release version
            ("1.2.3 (built with v10.0.0)", "1.2.4 (built with v10.0.0)"),
            ("1.2.2 (built with v11.0.0)", "1.2.3 (built with v10.0.0)"),
            ("1.2.3 [built with v10.0.0]", "1.2.4 [built with v10.0.0]"),
            (
                "build41 (released 2026.01.03)",
                "build42 (released 2026.01.03)",
            ),
            ("Tool (version v1.9.0)", "Tool (version v1.10.0)"),
            ("Tool (v1.9.0)", "Tool (v1.10.0)"),
            ("Tool(v1.9.0)", "Tool(v1.10.0)"),
            ("(1.9.0)", "(1.10.0)"),
            ("[v1.9.0]", "[v1.10.0]"),
            ("v.0.9.0", "v.0.10.0"),
            ("tool-v.0.9.0", "tool-v.0.10.0"),
            // Attached release/revision/build prefixes (including with numeric
            // suffixes, after separators, and before trailing date annotations)
            ("r9", "r10"),
            ("r25b", "r26"),
            ("r25-1", "r26-1"),
            ("r25 (2026-01-03)", "r26 (2026-01-03)"),
            ("pkg/r9", "pkg/r10"),
            ("s3-r9", "s3-r10"),
            ("s3-r9-1", "s3-r10-1"),
            ("rev9", "rev10"),
            ("rel2.9", "rel2.10"),
            ("rel.2.9", "rel.2.10"),
            ("ver1.9.0", "ver1.10.0"),
            ("ver.1.9.0", "ver.1.10.0"),
            ("ver1.2.3-1", "ver1.2.4-1"),
            ("ver1.2.3 (2026-01-03)", "ver1.2.4 (2026-01-03)"),
            ("tool-ver1.9.0", "tool-ver1.10.0"),
            ("k3d-ver1.9.0", "k3d-ver1.10.0"),
            ("k3d-ver1.2.3-1", "k3d-ver1.2.4-1"),
            ("version9", "version10"),
            ("build9", "build10"),
            ("build42-1", "build43-1"),
            ("tool-build42-1", "tool-build43-1"),
            ("build41 (2026-01-03)", "build42 (2026-01-03)"),
            ("build41(2026-01-03)", "build42(2026-01-03)"),
            ("build41 - 2026-01-03", "build42 - 2026-01-03"),
            ("build41, 2026-01-03", "build42, 2026-01-03"),
            ("jq1.8.2 (2026-01-03)", "jq1.8.3 (2026-01-03)"),
            ("openssl1.1.1a", "openssl1.1.1k"),
            ("openssl1.1.1w", "openssl1.1.2"),
            // Unicode prefixes
            ("工具-v1.9.0", "工具-v1.10.0"),
            // Cross-prefix upgrades
            ("v0.9.0", "1.0.0"),
            ("0.0.0", "artcraft-v0.41.1"),
            ("1.3.4", "1.17.3 (latest)"),
        ] {
            assert_eq!(
                compare(older, newer),
                Ordering::Less,
                "expected {older} < {newer}"
            );
            assert_eq!(
                compare(newer, older),
                Ordering::Greater,
                "expected {newer} > {older}"
            );
        }
    }

    #[test]
    fn semver_and_alternative_prerelease_precedence() {
        // SemVer 2.0.0 §11 canonical precedence chain (including dot vs hyphen
        // identifier boundaries, numeric < alphanumeric identifier rules, and
        // treating all hyphenated tags like `-post.1` / `-stable` as prereleases).
        let ordered = [
            "1.0.0-0.3.7",
            "1.0.0-1",
            "1.0.0-1.2",
            "1.0.0-2",
            "1.0.0-10",
            "1.0.0-1-2",
            "1.0.0-1a",
            "1.0.0-alpha",
            "1.0.0-alpha.0",
            "1.0.0-alpha.1",
            "1.0.0-alpha.1.0",
            "1.0.0-alpha.2",
            "1.0.0-alpha.10",
            "1.0.0-alpha.beta",
            "1.0.0-alpha-1",
            "1.0.0-alpha-2",
            "1.0.0-alpha-10",
            "1.0.0-alpha1",
            "1.0.0-alpha2",
            "1.0.0-alpha10",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-post.1",
            "1.0.0-post.2",
            "1.0.0-pre",
            "1.0.0-pre.2",
            "1.0.0-preview.1",
            "1.0.0-rc",
            "1.0.0-rc.1",
            "1.0.0-rc.1.1",
            "1.0.0-rc.2",
            "1.0.0-rc.10",
            "1.0.0-rc-1",
            "1.0.0-rc-2",
            "1.0.0-rc-10",
            "1.0.0-rc1",
            "1.0.0-rc2",
            "1.0.0-rc10",
            "1.0.0-release",
            "1.0.0-stable",
            "1.0.0",
            "1.0.1-alpha.1",
            "1.0.1",
        ];

        for pair in ordered.windows(2) {
            assert_eq!(
                compare(pair[0], pair[1]),
                Ordering::Less,
                "expected {} < {}",
                pair[0],
                pair[1]
            );
        }

        // Alternative pre-release styles and valid SemVer hyphenated prereleases.
        for (older, newer) in [
            // Case-sensitive ASCII and leading-zero SemVer alphanumeric ordering
            ("1.2.3-Build", "1.2.3-build"),
            ("1.2.3-RC.1", "1.2.3-rc.1"),
            ("1.2.3-rc001", "1.2.3-rc01"),
            ("1.2.3-rc01", "1.2.3-rc1"),
            ("1.2.3-rc01", "1.2.3-rc02"),
            ("1.2.3-rc02", "1.2.3-rc10"),
            ("1.2.3-01a", "1.2.3-1a"),
            ("1.2.3-1a", "1.2.3-2a"),
            ("1.2.3-2a", "1.2.3-10a"),
            ("1.2.3-alpha.1", "1.2.3-alpha-1"),
            ("1.0.0-stable", "1.0.0"),
            ("1.0.0-post.1", "1.0.0"),
            ("1.0.0-final", "1.0.0"),
            ("1.0.0-ga", "1.0.0"),
            ("1.0.0-release", "1.0.0"),
            ("v0.1.0-alpha.5", "v0.1.0-alpha.10"),
            ("v0.4.0-beta.3", "v0.4.0"),
            ("v0.7.0-pre.2", "v0.7.0"),
            ("v13.0.0-alpha.0", "v13.0.0"),
            ("1.0.0-dev.1", "1.0.0-dev.10"),
            ("1.0.0-dev.10", "1.0.0"),
            ("1.0.0-nightly.20260109", "1.0.0-nightly.20260110"),
            ("1.0.0-nightly.20260110", "1.0.0"),
            ("1.0.0-canary.1", "1.0.0"),
            ("1.0.0-SNAPSHOT", "1.0.0"),
            ("1.0.0.rc1", "1.0.0.Final"),
            ("1.0.0~alpha1", "1.0.0~beta1"),
            ("1.0.0~rc1", "1.0.0~rc2"),
            ("1.0.0~rc2", "1.0.0"),
            ("1.0.0~post1", "1.0.0"),
            ("1.0.0.dev1", "1.0.0"),
            ("1.0.0.alpha.1", "1.0.0.alpha.10"),
            ("1.0.0.rc1", "1.0.0.rc10"),
            ("1.0.0.rc10", "1.0.0"),
            ("1.0.0_beta1", "1.0.0_beta2"),
            ("1.0.0_beta2", "1.0.0"),
            ("1.0.0a1", "1.0.0a10"),
            ("1.0.0a10", "1.0.0b1"),
            ("1.0.0b1", "1.0.0c1"),
            ("1.0.0c1", "1.0.0rc1"),
            ("1.0.0rc1", "1.0.0rc10"),
            ("1.0.0rc10", "1.0.0"),
            ("3.4.0-M1", "3.4.0-M2"),
            ("3.4.0-M2", "3.4.0-M10"),
            ("3.4.0-M10", "3.4.0-RC1"),
            ("3.4.0-RC1", "3.4.0"),
            ("3.4.0.M1", "3.4.0.M2"),
            ("3.4.0.M2", "3.4.0.M10"),
            ("3.4.0.M10", "3.4.0.RC1"),
            ("3.4.0.RC1", "3.4.0"),
            ("3.4.0M1", "3.4.0M10"),
            ("3.4.0M10", "3.4.0"),
            ("3.4.0.milestone.1", "3.4.0"),
            ("1.0.0-rc.1 (latest)", "1.0.0 (latest)"),
            ("1.0.0-rc.1+build.99", "1.0.0+build.1"),
            ("tool-1.0.0-rc1.tar.gz", "tool-1.0.0-rc2.tar.gz"),
            ("tool-1.0.0-rc2.tar.gz", "tool-1.0.0.tar.gz"),
            ("0.0.0-alpha", "0.0.0"),
        ] {
            assert_eq!(
                compare(older, newer),
                Ordering::Less,
                "expected {older} < {newer}"
            );
        }
    }

    #[test]
    fn post_release_and_patch_letter_precedence() {
        let ordered = [
            "1.1.1-post.1",
            "1.1.1-rc.1",
            "1.1.1-stable",
            "1.1.1",
            "1.1.1_1",
            "1.1.1_2",
            "1.1.1_10",
            "1.1.1a",
            "1.1.1b",
            "1.1.1c",
            "1.1.1k",
            "1.1.1m",
            "1.1.1p1",
            "1.1.1p2",
            "1.1.1p10",
            "1.1.1.post.1",
            "1.1.1.post.2",
            "1.1.1.post.10",
            "1.1.1.post1",
            "1.1.1.post2",
            "1.1.1post10",
            "1.1.1w",
            "1.1.2",
        ];

        for pair in ordered.windows(2) {
            assert_eq!(
                compare(pair[0], pair[1]),
                Ordering::Less,
                "expected {} < {}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn calver_and_timestamp_versions() {
        for (older, newer) in [
            ("2026.01.09", "2026.01.10"),
            ("2026.9.1", "2026.10.1"),
            ("2026.12.06", "2026.12.10"),
            ("25.07.1", "25.10.0"),
            ("2024-01-09", "2024-01-10"),
            ("2024-01-31", "2024-02-01"),
            ("2024-12-31", "2025-01-01"),
            ("2024-02-03", "2024-02-03-1"),
            ("2024-02-03-1", "2024-02-04"),
            ("release-2024-01-09", "release-2024-01-10"),
            ("20240203", "20240204"),
            ("20240203-090809-5046fc22", "20240203-110809-5046fc22"),
            ("20240203-110809-5046fc22", "20240203-120000-12345678"),
            ("20240203-110809-5046fc22", "20240204-090000-abcdef12"),
        ] {
            assert_eq!(
                compare(older, newer),
                Ordering::Less,
                "expected {older} < {newer}"
            );
        }
        assert_eq!(
            compare("20240203-110809-5046fc22", "20240203-110809-5046fc22"),
            Ordering::Equal
        );
    }

    #[test]
    fn opaque_non_numeric_and_commit_hash_versions() {
        assert_eq!(compare("First release", "First release"), Ordering::Equal);
        assert_eq!(compare("stable", "stable"), Ordering::Equal);
        assert_eq!(compare("nightly", "nightly"), Ordering::Equal);
        assert_eq!(compare("", ""), Ordering::Equal);
        assert_eq!(compare("   ", ""), Ordering::Equal);
        assert_eq!(compare("v", "v"), Ordering::Equal);
        assert_eq!(compare("v-", "v-"), Ordering::Equal);
        assert_eq!(compare("", "First release"), Ordering::Less);
        assert_eq!(compare("First release", "Second release"), Ordering::Less);
        assert_eq!(compare("First release", "v0.1.0"), Ordering::Less);
        assert_eq!(compare("stable", "v0.13.0"), Ordering::Less);
        assert_eq!(compare("v0.13.0", "stable"), Ordering::Greater);
        // Both letter-leading and digit-leading hex commit hashes stay opaque.
        assert_eq!(compare("deadbeef", "deadbeef"), Ordering::Equal);
        assert_eq!(compare("a1b2c3d", "a1b2c3d"), Ordering::Equal);
        assert_ne!(compare("a1b2c3d", "b1b2c3d"), Ordering::Equal);
        assert_ne!(compare("foo-a1b2c3d", "foo-b1b2c3d"), Ordering::Equal);
        assert_eq!(compare("0df1234", "a123456"), Ordering::Less);
        assert_eq!(compare("a123456", "0df1234"), Ordering::Greater);
        assert_eq!(compare("foo-0df1234", "foo-a123456"), Ordering::Less);
        assert_eq!(
            compare(
                "0123456789abcdef0123456789abcdef01234567",
                "abcdef0123456789abcdef0123456789abcdef01"
            ),
            Ordering::Less
        );
        assert_eq!(compare(".1.2", ".1.2"), Ordering::Equal);
    }

    #[test]
    fn check_update_handles_mixed_numeric_and_opaque_tag_switches() {
        // Switching from numeric to a non-empty opaque tag accepts the update.
        assert_eq!(check_update("weekly", "v1.2.3"), VersionCheck::Newer);
        assert_eq!(check_update("stable", "v1.2.3"), VersionCheck::Newer);
        assert_eq!(check_update("nightly", "1.2.3"), VersionCheck::Newer);
        // Next run with the same opaque tag is up to date.
        assert_eq!(check_update("weekly", "weekly"), VersionCheck::Same);
        // Switching back from opaque to numeric also accepts the update.
        assert_eq!(check_update("v1.3.0", "weekly"), VersionCheck::Newer);
        assert_eq!(check_update("v0.1.0", "First release"), VersionCheck::Newer);
        // An empty scraped version never clobbers an installed version.
        assert_eq!(check_update("", "v1.2.3"), VersionCheck::Older);
        assert_eq!(check_update("   ", "v1.2.3"), VersionCheck::Older);
        // Normal numeric and SemVer comparisons.
        assert_eq!(
            check_update("1.17.3 (latest)", "1.3.4"),
            VersionCheck::Newer
        );
        assert_eq!(
            check_update("1.3.4", "1.17.3 (latest)"),
            VersionCheck::Older
        );
        assert_eq!(
            check_update("1.17.3 (latest)", "1.17.3"),
            VersionCheck::Same
        );
        assert_eq!(check_update("1.0.0", "1.0.0-stable"), VersionCheck::Newer);
        assert_eq!(check_update("1.0.0", "1.0.0-post.1"), VersionCheck::Newer);
        assert_eq!(check_update("build43-1", "build42-1"), VersionCheck::Newer);
        assert_eq!(check_update("a123456", "0df1234"), VersionCheck::Newer);
        assert_eq!(
            check_update("64-bit v1.2.4", "64-bit v1.2.3"),
            VersionCheck::Newer
        );
        assert_eq!(
            check_update("1.2.3-build", "1.2.3-Build"),
            VersionCheck::Newer
        );
        assert_eq!(
            check_update("1.2.4 (built with v10.0.0)", "1.2.3 (built with v10.0.0)"),
            VersionCheck::Newer
        );
        assert_eq!(
            check_update("1.2.2 (built with v11.0.0)", "1.2.3 (built with v10.0.0)"),
            VersionCheck::Older
        );
        assert_eq!(check_update("1.2.3-rc1", "1.2.3-rc01"), VersionCheck::Newer);
    }

    #[test]
    fn arbitrarily_large_numeric_components_do_not_overflow() {
        let a = "1.99999999999999999999999999999999999999999.0";
        let b = "1.100000000000000000000000000000000000000000.0";
        assert_eq!(compare(a, b), Ordering::Less);
        assert_eq!(compare(b, a), Ordering::Greater);

        let pre_a = "1.0.0-alpha.99999999999999999999999999999999999999999";
        let pre_b = "1.0.0-alpha.100000000000000000000000000000000000000000";
        assert_eq!(compare(pre_a, pre_b), Ordering::Less);
    }

    #[test]
    fn ordering_is_reflexive_antisymmetric_and_transitive() {
        let samples = [
            "",
            "First release",
            "0df1234",
            "a123456",
            "a1b2c3d",
            "b1b2c3d",
            "stable",
            "weekly",
            "0.0.0-alpha",
            "0.0.0",
            "0.4.0-alpha",
            "v0.4.0-beta.3",
            "v0.4.0",
            "v0.9",
            "v0.9.0",
            "v0.10.0",
            "1.0.0-1",
            "1.0.0-1a",
            "1.0.0-alpha.1",
            "1.0.0-alpha-1",
            "1.0.0-alpha1",
            "1.0.0-Build",
            "1.0.0-build",
            "1.0.0-post.1",
            "1.0.0-rc01",
            "1.0.0-rc1",
            "1.0.0-rc.1",
            "1.0.0-stable",
            "1.0.0a1",
            "1.0.0",
            "1.0.0_1",
            "1.0.0.post.1",
            "1.0.0.post1",
            "1.1.1a",
            "1.1.1b",
            "1.1.1p10",
            "1.3.4",
            "1.17.3",
            "(1.17.3)",
            "1.17.3 (latest)",
            "1.17.3+build.1",
            "jq-1.8.2",
            "jq1.8.2-1",
            "pkg@1.8.2",
            "redbean-2.2.com",
            "Audacity-4.0.2",
            "artcraft-v0.41.1",
            "r9",
            "r10",
            "build41 (2026-01-03)",
            "build42 (2026-01-03)",
            "build42-1",
            "build43-1",
            "25.07.1",
            "2026.12.06",
            "20240203-110809-5046fc22",
        ];
        let parsed: Vec<Version> = samples.iter().map(|s| Version::parse(s)).collect();

        for a in &parsed {
            assert_eq!(a.cmp(a), Ordering::Equal);
            for b in &parsed {
                let ab = a.cmp(b);
                let ba = b.cmp(a);
                assert_eq!(ab, ba.reverse());
                assert_eq!(ab == Ordering::Equal, a == b);
                for c in &parsed {
                    if ab != Ordering::Greater && b.cmp(c) != Ordering::Greater {
                        assert_ne!(a.cmp(c), Ordering::Greater);
                    }
                }
            }
        }
    }
}
