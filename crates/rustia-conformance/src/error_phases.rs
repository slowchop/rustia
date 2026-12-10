//! Oracle expectations distinguish malformed source from errors raised by guest execution.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Frontend,
    Runtime,
}

pub(super) struct ErrorPhases(BTreeMap<String, Phase>);

impl ErrorPhases {
    pub fn load(repo: &Path, cases: &[Case<'_>]) -> Result<Self> {
        let path = repo.join("conformance/compiled-error-phases.tsv");
        let text = fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        Self::parse(&text, cases)
    }

    pub(super) fn parse(text: &str, cases: &[Case<'_>]) -> Result<Self> {
        let mut phases = BTreeMap::new();
        for line in text
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let (id, phase) = match line.split_once('\t') {
                Some((id, "runtime")) => (id, Phase::Runtime),
                Some((id, "frontend")) => (id, Phase::Frontend),
                _ => return Err(Error::new(format!("invalid expected error phase: {line}"))),
            };
            if phases.insert(id.to_owned(), phase).is_some() {
                return Err(Error::new(format!("{id}: duplicate expected error phase")));
            }
        }
        let required: BTreeSet<_> = cases
            .iter()
            .filter(|c| {
                c.oracle == OracleStatus::Luau0709 && matches!(c.expect, Expect::ErrorContains(_))
            })
            .map(|c| c.id)
            .collect();
        let listed: BTreeSet<_> = phases.keys().map(String::as_str).collect();
        if listed != required {
            return Err(Error::new(format!(
                "expected error phases disagree with manifest: missing {:?}, unexpected {:?}",
                required.difference(&listed),
                listed.difference(&required)
            )));
        }
        Ok(Self(phases))
    }

    /// A matching diagnostic only counts at the phase declared by the fixture contract.
    pub fn check_frontend(
        &self,
        case: &Case<'_>,
        result: &std::result::Result<Program, String>,
    ) -> Result<()> {
        match (self.0.get(case.id), result) {
            (Some(Phase::Frontend), Err(e)) => case.check_outcome(&Err(e.clone())),
            (Some(Phase::Frontend), Ok(_)) => Err(Error::new(format!(
                "{}: expected frontend rejection, compilation succeeded",
                case.id
            ))),
            (_, Err(e)) => Err(Error::new(format!(
                "{}: expected guest execution, frontend rejected source: {e}",
                case.id
            ))),
            (_, Ok(_)) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiled_corpus_phases_cover_every_expected_error_exactly_once() {
        let case = Case::parse("test.phase\tcontrol\tcontrol.test\tReproducibleStandard\tluau-0.709\terror_contains:argument\tconformance/fixtures/test.luau",1).unwrap();
        let cases = [case];
        for invalid in [
            "",
            "test.phase\tinvalid",
            "test.phase\truntime\ntest.phase\tfrontend",
            "test.phase\truntime\ntest.other\tfrontend",
        ] {
            assert!(ErrorPhases::parse(invalid, &cases).is_err(), "{invalid}");
        }
        assert!(ErrorPhases::parse("test.phase\truntime", &cases).is_ok());
    }
}
