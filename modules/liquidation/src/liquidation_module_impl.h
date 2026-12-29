#pragma once

#include <atomic>
#include <mutex>
#include <string>
#include <vector>

#include <logos_json.h>
#include <logos_module_context.h>

// Universal Logos core module for the collateral auctions of one stablecoin. Rust
// liquidation_ffi reads the chain, computes every amount and builds the transactions. This
// adapter holds the settings and the scan's cursor, and submits through the wallet.
class LiquidationModuleImpl : public LogosModuleContext {
public:
    LiquidationModuleImpl() = default;
    ~LiquidationModuleImpl() = default;

    /// The configured liquidation program, without asking the network.
    LogosMap programInfo();

    /// Read the deployment's addresses, settings and what stops liquidations now.
    LogosMap deployment();

    /// Read more blocks to find positions and auctions. Call it until `upToDate`.
    LogosMap sync(const LogosMap& request);

    /// Read the listed positions, riskiest first, and the auctions, all at one block.
    LogosMap overview();

    /// Preview a liquidation: what is seized, the reward, the debt and why it would be refused.
    LogosMap previewLiquidate(const LogosMap& request);

    /// Preview a bid: what it pays and gets, the change, and the same after someone else's bid.
    LogosMap previewBid(const LogosMap& request);

    /// Preview the owner's claim of the collateral an auction did not need.
    LogosMap previewClaim(const LogosMap& request);

    /// Liquidate a position. The wallet signs for the fee payer only.
    LogosMap liquidate(const LogosMap& request);

    /// Bid stablecoins for discounted collateral, signed by the paying holding.
    LogosMap placeBid(const LogosMap& request);

    /// Claim the rest of an ended auction, signed by the owner of the liquidated position.
    LogosMap claimCollateral(const LogosMap& request);

    /// What became of a sent transaction: pending, applied or reverted.
    LogosMap transactionStatus(const LogosMap& request);

    /// The nonces of accounts, by the id they were asked for, and the chain's height.
    LogosMap accountNonces(const LogosMap& request);

    /// Which of the accounts hold the collateral and the stablecoin. An account that can't be
    /// read is an error, never a missing one.
    LogosMap tokenHoldings(const LogosMap& request);

private:
    using Operation = char* (*)(const char*);

    LogosMap settings(bool with_program);
    std::string normalizeAccountId(const std::string& id);
    // The wallet's public accounts in hex. Throws when it doesn't say.
    std::vector<std::string> walletAccounts();
    bool walletHolds(const std::vector<std::string>& account_ids);
    LogosMap preview(Operation operation, const LogosMap& request);
    LogosMap submit(Operation operation, const LogosMap& request);
    LogosMap sendPlan(const LogosMap& plan, const std::string& payer, bool dry_run,
                      const std::string& maximum_fee = {});
    // Throws when the balance can't be read.
    bool payerIsShort(const std::string& payer, const std::string& held);
    void addDryRun(LogosMap& preview, const LogosMap& plan, const std::string& payer);

    LogosMap cursor();
    void keepCursor(const LogosMap& cursor);
    std::string cursorFile();

    std::mutex cursorMutex_;
    std::string cursorJson_;
    // Whether the last overview listed as many as it can, so that the wallet's own may be missing.
    std::atomic<bool> longList_{false};
};
