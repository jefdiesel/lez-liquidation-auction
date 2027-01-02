//! The programs of deployments this module knows, by the image IDs of their official builds.
//!
//! A program's code and the header that names its image come from the same node. A node that lies
//! can serve code of its own with a header to match. The image IDs here come from the builds, so
//! they don't depend on any node.

use clock_core::clock_actor;
use sequencer_reads::image_id;

use crate::{ids::parse_id, LiquidationError, LiquidationResult};

/// An image ID as risc0 has it.
type Image = [u32; 8];

/// By program address. The images are in `programs/liquidation/DECISIONS.md`, section 9. A program
/// that its administrator replaces needs a new entry, and is refused until then.
///
/// The network's clock is not here: it has one address on every network and another image on each,
/// and the one the testnet runs is no published build of LEZ. It runs in public, so the network
/// uses its own. Other code for it here could only make a trial run wrong.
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

/// [`image_of`], in the deployment of `liquidation`. Where that one is known or listed, all of its
/// programs must be. Which programs those are comes from the node too, so it could name another one
/// that is really deployed.
///
/// # Errors
/// `program_not_known` for one that isn't, but for the network's clock.
pub fn image_in(
    liquidation: &str,
    program: &str,
    images: &str,
) -> LiquidationResult<Option<Image>> {
    let image = image_of(program, images)?;
    if image.is_none()
        && image_of(liquidation, images)?.is_some()
        && parse_id(program)? != clock_actor().program_account_id
    {
        return Err(LiquidationError("program_not_known"));
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_deployment_has_only_known_programs() {
        let clock = hex(clock_actor().program_account_id.value());
        let (other, own) = ("22".repeat(32), "11".repeat(32));
        let known = KNOWN[3].0;
        assert_eq!(
            image_in(known, &other, ""),
            Err(LiquidationError("program_not_known"))
        );
        assert_eq!(image_in(known, &clock, ""), Ok(None));
        assert!(image_in(known, KNOWN[0].0, "").unwrap().is_some());
        let list = format!("{other}={own}");
        assert_eq!(image_in(known, &other, &list).unwrap(), image_id(&own));
        assert_eq!(image_in(&own, &other, ""), Ok(None));
        // One that the host lists is known in the same way.
        let list = format!("{own}={other}");
        assert!(image_in(&own, &own, &list).unwrap().is_some());
        assert_eq!(image_in(&own, &clock, &list), Ok(None));
        assert_eq!(
            image_in(&own, &other, &list),
            Err(LiquidationError("program_not_known"))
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
