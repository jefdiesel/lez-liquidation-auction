//! Print the liquidation program's PDAs: the house and the ledger, and with a position and a nonce
//! that auction and its proceeds holding.
//!
//! Usage:
//!   cargo run -q -p liquidation_program --example liquidation_pdas -- \
//!     <liquidation_program_id> [<position_account_id> <nonce>]
//!
//! Ids are base58. A program is addressed by the account id of its deployed header.

use std::str::FromStr;

use lee_core::account::AccountId;
use liquidation_core::{
    compute_auction_pda, compute_house_pda, compute_ledger_pda, compute_proceeds_pda,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (program, auction) = match args.as_slice() {
        [program] => (program, None),
        [program, position, nonce] => (program, Some((position, nonce))),
        _ => {
            eprintln!(
                "usage: liquidation_pdas <liquidation_program_id> [<position_account_id> <nonce>]"
            );
            std::process::exit(1);
        }
    };
    let program =
        AccountId::from_str(program).expect("liquidation program id must be a base58 account id");

    println!("house    {}", compute_house_pda(program));
    println!("ledger   {}", compute_ledger_pda(program));
    if let Some((position, nonce)) = auction {
        let position = AccountId::from_str(position).expect("position must be a base58 account id");
        let nonce = nonce.parse().expect("nonce must be a u64");
        let auction = compute_auction_pda(program, position, nonce);
        println!("auction  {auction}");
        println!("proceeds {}", compute_proceeds_pda(program, auction));
    }
}
