//! The programs of deployments this module knows, by the image IDs of their official builds.
//!
//! A program's code and the header that names its image come from the same node. A node that lies
//! can serve code of its own with a header to match. The image IDs here come from the builds, so
//! they don't depend on any node.

use clock_core::clock_actor;
use sequencer_reads::image_id;
use serde::Deserialize;
use serde_json::json;

use crate::{ids::parse_id, LiquidationError, LiquidationResult};

/// An image ID as risc0 has it.
type Image = [u32; 8];

/// By program address. The images are in `programs/liquidation/DECISIONS.md`, section 9. A program
/// that its administrator replaces needs a new entry, and is refused until then.
const KNOWN: [(&str, &str); 4] = [
    // Logos's public testnet, the instance of 28 December 2026: token, twap_oracle, stablecoin and
    // liquidation.
    (
        "3eda779cf240a1dc7221beb67dac6fb118fe60058ccfa67bae13dec6b87f314b",
        "9949397c3574d6324573a325d88109d1381812af4d99a83fbb53bf69104ec3f5",
    ),
    (
        "987c308c4e2387d1df70b9da5aeaca251a97ef5c0670cb54a7b5564c6f29baae",
        "3b5f98c9d79d2e98bbc932a523860ed84b5957809759c7acd0f45d4fcc06fc6f",
    ),
    (
        "c907254fed7b99660c69285a14cb5378d5aa22101e4a40a159af279db103ca0c",
        "db21e00ff84a25854a5ae0827199c9d9b78e0e4e1835eeca858ece6babd526d6",
    ),
    (
        "58ae9e6052bbb5d5242c90a7b443111059060099aa4ebf5020d8189669f26498",
        "da09dbc93408bf54994ea2af9b6be47be3c96f8fd0682af6ff3ad74857973677",
    ),
];

/// The network's clock has one address on every network and another build on each.
const CLOCK: [&str; 2] = [
    // Logos's public testnet, as of 1 January 2027. No published build of LEZ has this image.
    "f867a36a4a5fed88fc460ff86981aeaaa6cbcf5a266c0af66f3f58dd00b5e72d",
    // LEZ v0.4.1, which local chains run.
    "64c58dde0d0da8e0a9b8d77e83ed52cb6c9b7e09e71e2313abac6c38278104e3",
];

/// The image a program must have, if this module or the host knows it. `images` is the host's own
/// list, `address=image` separated by commas, and goes before the one above.
///
/// # Errors
/// `invalid_program_images` if the host's list can't be read: a typing error must not turn the
/// check off.
pub fn image_of(program: &str, images: &str) -> LiquidationResult<Option<Image>> {
    const INVALID: LiquidationError = LiquidationError("invalid_program_images");
    let program = parse_id(program)?;
    for entry in images
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (address, image) = entry.split_once('=').ok_or(INVALID)?;
        let address = parse_id(address.trim()).map_err(|_| INVALID)?;
        let image = image_id(image.trim()).ok_or(INVALID)?;
        if address == program {
            return Ok(Some(image));
        }
    }
    KNOWN
        .iter()
        .find(|(address, _)| parse_id(address).is_ok_and(|address| address == program))
        .map(|(_, image)| image_id(image).ok_or(INVALID))
        .transpose()
}

pub(crate) const NOT_KNOWN: LiquidationError = LiquidationError("program_not_known");

/// Whether it is the network's clock.
///
/// # Errors
/// `invalid_account_id`.
pub fn is_clock(program: &str) -> LiquidationResult<bool> {
    Ok(parse_id(program)? == clock_actor().program_account_id)
}

/// [`image_of`], for a program whose code this device is to run: it must have one of these. The
/// clock has [several](CLOCK), unless the host names one.
///
/// # Errors
/// `program_not_known` for one without a known image, whatever the deployment.
pub fn images_to_run(program: &str, images: &str) -> LiquidationResult<Vec<Image>> {
    match image_of(program, images)? {
        Some(image) => Ok(vec![image]),
        None if is_clock(program)? => Ok(CLOCK.into_iter().filter_map(image_id).collect()),
        None => Err(NOT_KNOWN),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgramsRequest {
    pub liquidation_program_id: String,
    pub programs: Vec<String>,
    #[serde(default)]
    pub images: String,
    /// The source of the price, where the host names one: that is the host's own word.
    #[serde(default)]
    pub price_source_program: String,
}

/// Whether a public transaction may name `programs`. Which ones a deployment has comes from the
/// node, so it could name another one that is really deployed. Where the liquidation program is a
/// known one, the others must be too. Somebody's own deployment that isn't listed is taken as it
/// is.
///
/// # Errors
/// `program_not_known` for one that isn't. The network's clock is known by its address: in public
/// only the network runs it.
pub fn known(request: ProgramsRequest) -> LiquidationResult {
    if image_of(&request.liquidation_program_id, &request.images)?.is_some() {
        let named = match request.price_source_program.as_str() {
            "" => None,
            source => Some(parse_id(source)?),
        };
        for program in &request.programs {
            let fine = Some(parse_id(program)?) == named
                || is_clock(program)?
                || image_of(program, &request.images)?.is_some();
            if !fine {
                return Err(NOT_KNOWN);
            }
        }
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_code_with_a_known_image_runs_here() {
        let clock = hex(clock_actor().program_account_id.value());
        let (other, own) = ("22".repeat(32), "11".repeat(32));
        let run = |program: &str, images: &str| images_to_run(program, images);
        assert_eq!(run(&other, ""), Err(NOT_KNOWN));
        assert_eq!(
            run(KNOWN[0].0, "").unwrap(),
            [image_id(KNOWN[0].1).unwrap()]
        );
        let list = format!("{other}={own}");
        assert_eq!(run(&other, &list).unwrap(), [image_id(&own).unwrap()]);
        assert_eq!(run(&own, &list), Err(NOT_KNOWN));
        // The clock has a build for each network. One that the host lists is the only one then.
        let known = CLOCK.map(|image| image_id(image).unwrap());
        assert_eq!(run(&clock, "").unwrap(), known);
        let list = format!("{clock}={own}");
        assert_eq!(run(&clock, &list).unwrap(), [image_id(&own).unwrap()]);
    }

    #[test]
    fn a_known_deployment_has_only_known_programs() {
        let clock = hex(clock_actor().program_account_id.value());
        let (other, own) = ("22".repeat(32), "11".repeat(32));
        let ask = |liquidation: &str, programs: &[&str], images: &str| {
            known(ProgramsRequest {
                liquidation_program_id: liquidation.to_owned(),
                programs: programs.iter().map(|&program| program.to_owned()).collect(),
                images: images.to_owned(),
                price_source_program: "33".repeat(32),
            })
            .map(|_| ())
        };
        let ours = KNOWN[3].0;
        assert_eq!(ask(ours, &[KNOWN[0].0, &clock, ours], ""), Ok(()));
        assert_eq!(ask(ours, &[KNOWN[0].0, &other], ""), Err(NOT_KNOWN));
        assert_eq!(ask(ours, &[&other], &format!("{other}={own}")), Ok(()));
        assert_eq!(ask(ours, &[&"33".repeat(32)], ""), Ok(()));
        // Somebody's own, until the host lists it.
        assert_eq!(ask(&own, &[&other], ""), Ok(()));
        let list = format!("{own}={other}");
        assert_eq!(ask(&own, &[&own, &clock], &list), Ok(()));
        assert_eq!(ask(&own, &[&own, &other], &list), Err(NOT_KNOWN));
        assert_eq!(
            ask(&own, &[], "x"),
            Err(LiquidationError("invalid_program_images"))
        );
    }

    fn hex(bytes: &[u8; 32]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn known_programs_have_one_image_and_the_hosts_list_goes_first() {
        let own = "11".repeat(32);
        for (address, image) in KNOWN {
            assert_eq!(image_of(address, "").unwrap(), image_id(image));
            assert!(image_id(image).is_some());
            let list = format!("{address}={own}");
            assert_eq!(image_of(address, &list).unwrap(), image_id(&own));
        }
        let other = "22".repeat(32);
        assert_eq!(image_of(&other, "").unwrap(), None);
        let list = format!(" {} = {other} , {other}={own},", KNOWN[0].0);
        assert_eq!(image_of(&other, &list).unwrap(), image_id(&own));
    }

    #[test]
    fn a_list_with_a_mistake_does_not_turn_the_check_off() {
        let other = "22".repeat(32);
        for wrong in [
            "x",
            "a=b",
            &format!("{other}=12"),
            &format!("{other}:{other}"),
        ] {
            assert_eq!(
                image_of(&other, wrong),
                Err(LiquidationError("invalid_program_images")),
                "{wrong}"
            );
        }
    }
}
