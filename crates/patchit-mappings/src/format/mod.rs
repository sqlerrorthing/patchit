//! Mapping file formats.

pub(crate) mod proguard;
pub(crate) mod srg;
pub(crate) mod tiny;

use crate::error::Result;
use crate::model::Mappings;

/// A mappings file format. See the [crate docs](crate) for the namespaces
/// each one produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    TinyV1,
    TinyV2,
    /// ProGuard / R8 `mapping.txt`, as Mojang publishes.
    ProGuard,
    Srg,
    TsrgV1,
    TsrgV2,
}

impl Format {
    /// Guesses the format from the content.
    pub fn detect(text: &str) -> Option<Format> {
        let first = text
            .lines()
            .find(|l| !l.trim().is_empty() && !l.starts_with('#'))?;
        if first.starts_with("tiny\t2\t") {
            return Some(Format::TinyV2);
        }
        if first.starts_with("v1\t") {
            return Some(Format::TinyV1);
        }
        if first.starts_with("tsrg2 ") {
            return Some(Format::TsrgV2);
        }
        if ["PK:", "CL:", "FD:", "MD:"]
            .iter()
            .any(|p| first.starts_with(p))
        {
            return Some(Format::Srg);
        }
        if first.contains(" -> ") && first.trim_end().ends_with(':') {
            return Some(Format::ProGuard);
        }
        if !first.starts_with(char::is_whitespace) && first.split_whitespace().count() == 2 {
            return Some(Format::TsrgV1);
        }
        None
    }

    pub fn parse(self, text: &str) -> Result<Mappings> {
        match self {
            Format::TinyV1 => tiny::parse_v1(text),
            Format::TinyV2 => tiny::parse_v2(text),
            Format::ProGuard => proguard::parse(text),
            Format::Srg => srg::parse_srg(text),
            Format::TsrgV1 => srg::parse_tsrg1(text),
            Format::TsrgV2 => srg::parse_tsrg2(text),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::TinyV1 => "tiny v1",
            Format::TinyV2 => "tiny v2",
            Format::ProGuard => "proguard",
            Format::Srg => "srg",
            Format::TsrgV1 => "tsrg",
            Format::TsrgV2 => "tsrg2",
        }
    }
}

/// Lines with their numbers (from 1), without `\r`.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.strip_suffix('\r').unwrap_or(l)))
}
