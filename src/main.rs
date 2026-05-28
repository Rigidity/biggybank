use std::slice;

use anyhow::Result;
use chia_wallet_sdk::{clvm_traits::apply_constants, prelude::*};

// These are the values that get curried into the Rue puzzle.
// "Curried" values are permanent puzzle parameters, similar to constructor args.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ToClvm, FromClvm)]
#[clvm(curry)]
struct TemporaryBiggyBankArgs {
    // The hash of the compiled Rue module, so the curried puzzle can refer back
    // to the exact code it was built from.
    mod_hash: Bytes32,

    // Alice's public key. The puzzle uses this to make sure spends are signed by
    // the expected owner.
    public_key: PublicKey,

    // How long Alice must wait before she can "melt" the piggy bank and take the
    // funds back out.
    timelock_seconds: u64,
}

// This is the top-level solution passed when spending the piggy bank coin.
// It contains one action: either add more value or unlock the coin after time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ToClvm, FromClvm)]
#[clvm(list)]
struct TemporaryBiggyBankSolution {
    // The specific action Alice wants the piggy bank to perform.
    spend: PiggyBankSpend,
}

// The piggy bank has two possible spend paths:
// 1. Top up the bank by recreating it with a larger amount.
// 2. Melt the bank after the timelock expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ToClvm, FromClvm)]
#[clvm(transparent)]
enum PiggyBankSpend {
    // Keep the piggy bank alive, but increase the coin amount.
    TopUp(TopUpSpend),

    // Exit the piggy bank after the required delay has passed.
    Melt(MeltSpend),
}

#[derive(ToClvm, FromClvm)]
#[apply_constants]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[clvm(list)]
struct TopUpSpend {
    #[clvm(constant = 0)]
    spend_path: usize,

    // The amount currently locked in the piggy bank coin.
    old_amount: u64,

    // The amount the recreated piggy bank coin should contain.
    new_amount: u64,
}

#[derive(ToClvm, FromClvm)]
#[apply_constants]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[clvm(list)]
struct MeltSpend {
    #[clvm(constant = 1)]
    spend_path: usize,
}

compile_rue!(
    debug
    TemporaryBiggyBankArgs = TEMPORARY_BIGGY_BANK,
    "puzzles/temporary_biggy_bank.rue"
);

fn main() -> Result<()> {
    let mut sim = Simulator::new();
    let mut ctx = SpendContext::new();

    // Create Alice with a standard coin worth 1000 mojos in the simulator.
    let alice = sim.bls(1000);
    let p2 = StandardLayer::new(alice.pk);

    // Curry the Rue puzzle with Alice's public key and a 5-minute timelock.
    // The returned `puzzle` is the exact CLVM program that will lock the funds.
    let puzzle = ctx.curry(TemporaryBiggyBankArgs {
        mod_hash: TEMPORARY_BIGGY_BANK.hash.into(),
        public_key: alice.pk,
        timelock_seconds: 300,
    })?;

    // Chia coins are addressed by puzzle hash, not by the full puzzle program.
    let puzzle_hash = ctx.tree_hash(puzzle).into();

    // Spend Alice's original 1000-mojo coin into two new coins:
    // - 500 mojos locked in the piggy bank puzzle.
    // - 500 mojos returned to Alice as normal spendable change.
    p2.spend(
        &mut ctx,
        alice.coin,
        Conditions::new()
            .create_coin(puzzle_hash, 500, Memos::None)
            .create_coin(alice.puzzle_hash, 500, Memos::None),
    )?;

    // Submit the funding spend. Alice signs because her original coin is a
    // standard coin.
    sim.spend_coins(ctx.take(), slice::from_ref(&alice.sk))?;

    println!("Funded the piggy bank");

    // Reconstruct the two coins that were created by the funding spend.
    // Their parent is Alice's original coin id.
    let piggy_bank_coin = Coin::new(alice.coin.coin_id(), puzzle_hash, 500);
    let new_alice_coin = Coin::new(alice.coin.coin_id(), alice.puzzle_hash, 500);

    // Build a solution that chooses the top-up path.
    // This says: "the old piggy bank had 500, recreate it with 1000."
    let solution = ctx.alloc(&TemporaryBiggyBankSolution {
        spend: PiggyBankSpend::TopUp(TopUpSpend {
            old_amount: 500,
            new_amount: 1000,
        }),
    })?;

    // Spend the 500-mojo piggy bank coin using the top-up solution.
    ctx.spend(piggy_bank_coin, Spend::new(puzzle, solution))?;

    // The top-up spend recreates the piggy bank with 1000 mojos, so record the
    // new coin for the next part of the demo.
    let piggy_bank_coin = Coin::new(piggy_bank_coin.coin_id(), puzzle_hash, 1000);

    // Spend Alice's 500-mojo change coin alongside the piggy bank top-up.
    // The empty conditions are enough here because the demo only needs the
    // coin's value to fund the larger piggy bank output.
    p2.spend(&mut ctx, new_alice_coin, Conditions::new())?;

    // Submit the top-up spend bundle.
    sim.spend_coins(ctx.take(), slice::from_ref(&alice.sk))?;

    println!("Topped up the piggy bank");

    // Build a solution that chooses the melt path.
    let solution = ctx.alloc(&TemporaryBiggyBankSolution {
        spend: PiggyBankSpend::Melt(MeltSpend {}),
    })?;

    // Queue the spend for the 1000-mojo piggy bank coin.
    ctx.spend(piggy_bank_coin, Spend::new(puzzle, solution))?;

    // Move simulated time forward so the 5-minute timelock condition passes.
    let timestamp = sim.next_timestamp() - 1;
    sim.set_next_timestamp(timestamp + 300)?;

    // Submit the melt spend. If the timestamp were too early, this would fail.
    sim.spend_coins(ctx.take(), slice::from_ref(&alice.sk))?;

    println!("Melted the piggy bank");

    Ok(())
}
