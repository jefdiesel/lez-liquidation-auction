#pragma once

#include <atomic>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <vector>

#include <logos_json.h>
#include <logos_module_context.h>

// Universal Logos core module for the auctions of one stablecoin: of seized collateral, of surplus
// and of bad debt. Rust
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

    /// Read every auction of the given positions, the finished ones too, and whether the blocks
    /// read so far show that there are no others.
    LogosMap ownAuctions(const LogosMap& request);

    /// Read the ledger: bad debt, surplus, the terms, and the latest surplus and debt auction with
    /// the price now and when it moves next. `available` is false in a deployment without one.
    LogosMap system();

    /// Preview a liquidation: what is seized, the reward, the debt and why it would be refused.
    LogosMap previewLiquidate(const LogosMap& request);

    /// Preview a bid: what it pays and gets, the change, and the same after someone else's bid. It
    /// works at an auction of any kind, and `kind` says which: a collateral auction takes
    /// stablecoins for collateral, a surplus auction protocol tokens for stablecoins, a debt
    /// auction stablecoins for new protocol tokens. What is bought is always called collateral.
    LogosMap previewBid(const LogosMap& request);

    /// Preview the owner's claim of the collateral an auction did not need. It may go to a private
    /// account of the owner's; the claim itself is public, and names that account.
    LogosMap previewClaim(const LogosMap& request);

    /// Liquidate a position. The wallet signs for the fee payer only.
    LogosMap liquidate(const LogosMap& request);

    /// Bid at an auction of any kind, signed by the paying holding. If that is a private
    /// account the bid is proven on this device, which takes minutes: the answer has a proofId for
    /// proofStatus.
    LogosMap placeBid(const LogosMap& request);

    /// Claim the rest of an ended auction, signed by the owner of the liquidated position.
    LogosMap claimCollateral(const LogosMap& request);

    /// Preview burning surplus against bad debt, as much as there is of both.
    LogosMap previewSettle(const LogosMap& request);

    /// Burn surplus against bad debt. Anyone may; only the fee payer signs.
    LogosMap settle(const LogosMap& request);

    /// Preview the start of an auction: `kind` is "surplus", which sells a lot of stablecoins for
    /// protocol tokens, or "debt", which mints protocol tokens to cover a lot of bad debt.
    LogosMap previewStartAuction(const LogosMap& request);

    /// Start a surplus or a debt auction. Anyone may; only the fee payer signs.
    LogosMap startAuction(const LogosMap& request);

    /// Preview closing a surplus or a debt auction whose price has stayed at its limit: what is
    /// left goes back to the surplus or to the bad debt.
    LogosMap previewCloseAuction(const LogosMap& request);

    /// Close such an auction. Anyone may; only the fee payer signs.
    LogosMap closeAuction(const LogosMap& request);

    /// Preview one step of keeping the price going, at the oracle the house names: `step` is
    /// "record" for the live price, or "publish" for the average of the records.
    LogosMap previewUpdatePrice(const LogosMap& request);

    /// Record the live price, or publish the average. Anyone may; only the fee payer signs.
    LogosMap updatePrice(const LogosMap& request);

    /// Catch up with the chain and read the wallet's private accounts: { id, native, stablecoins,
    /// collateral, protocolTokens } each, null for a token it can't hold yet.
    LogosMap privateHoldings();

    /// Preview an empty holding of an asset (collateral, stablecoins or protocolTokens) on an account.
    LogosMap previewPrepareHolding(const LogosMap& request);

    /// Make an account able to hold an asset. A private account's is proven, as a private bid is.
    LogosMap prepareHolding(const LogosMap& request);

    /// Preview moving an amount of an asset (the same, or native) between accounts.
    LogosMap previewMoveTokens(const LogosMap& request);

    /// Move an asset between accounts of the wallet. With a private one it is proven, as a private
    /// bid is. A private sender isn't named in public; a private recipient is.
    LogosMap moveTokens(const LogosMap& request);

    /// How a private transaction is doing: proving, sent with its transactionId, or failed. It is
    /// sent as soon as it is proven. proof_not_found after a restart: it may have been sent.
    LogosMap proofStatus(const LogosMap& request);

    /// What became of a sent transaction: pending, applied or reverted.
    LogosMap transactionStatus(const LogosMap& request);

    /// The nonces of accounts, by the id they were asked for, and the chain's height. For a private
    /// account of the wallet it is a count kept on this device: one more for each state seen.
    LogosMap accountNonces(const LogosMap& request);

    /// Which of the accounts hold the collateral, the stablecoin and the protocol token. An account that can't be
    /// read is an error, never a missing one.
    LogosMap tokenHoldings(const LogosMap& request);

private:
    using Operation = char* (*)(const char*);
    enum class Kind { Liquidate, Bid, Claim, Price, Ledger, Funds };
    // A private transaction on its way through the wallet, which answers when it has sent it.
    struct Proof;

    LogosMap settings(bool with_program);
    std::string normalizeAccountId(const std::string& id);
    // The wallet's accounts in hex: the public or the private ones. Throws when it doesn't say.
    std::vector<std::string> walletAccounts(bool are_public = true);
    // The private ones, or while the wallet proves something, as it last gave them.
    std::set<std::string> privateIds();
    bool walletHolds(const std::vector<std::string>& account_ids);
    // The private accounts among those a request names, as the library takes them.
    LogosMap privateAccounts(const LogosMap& request, const std::set<std::string>& owned);
    LogosMap privateAccount(const std::string& id);
    // Refuses what a private account can't do, before anything is worked out.
    void checkPrivacy(Kind kind, const LogosMap& request, const std::string& payer,
                      const std::set<std::string>& owned);
    void syncPrivate();
    // The request with the settings that say which feed it is.
    LogosMap withFeed(const LogosMap& request);
    LogosMap preview(Operation operation, Kind kind, const LogosMap& request);
    LogosMap submit(Operation operation, Kind kind, const LogosMap& request);
    bool hasNothing(const std::string& private_id);
    LogosMap sendPlan(const LogosMap& plan, const std::string& payer, bool dry_run,
                      const std::string& maximum_fee, const std::set<std::string>& owned);
    // Runs or proves the programs on this device. Without `dry_run` the answer comes in `proof_`.
    LogosMap sendPrivately(const LogosMap& plan, const std::string& payer, bool dry_run,
                           const std::string& maximum_fee, const std::set<std::string>& owned);
    // Throws `program_not_known`.
    void requireKnown(const LogosMap& plan);
    std::vector<std::uint8_t> programCode(const std::string& program_id);
    // Throws while the wallet proves something: it answers nothing else meanwhile.
    void requireWallet();
    // Throws when the balance can't be read.
    bool payerIsShort(const std::string& payer, const std::string& held, bool is_public);
    void addDryRun(LogosMap& preview, const LogosMap& plan, const std::string& payer,
                   const std::set<std::string>& owned);
    std::string countedNonce(const std::string& id, const std::string& nonce);

    LogosMap cursor();
    void keepCursor(const LogosMap& cursor);
    std::string dataFile(const char* name);

    std::mutex cursorMutex_;
    std::string cursorJson_;
    // Whether the last overview listed as many as it can, so that the wallet's own may be missing.
    std::atomic<bool> longList_{false};

    // Shared with the wallet's answer, which can come after this object is gone.
    std::shared_ptr<Proof> proof_;
    std::mutex knownMutex_;
    // What the wallet said before, for while it is busy: ids in hex, and the sequencer.
    std::map<std::string, std::string> knownIds_;
    std::string knownSequencer_;
    std::set<std::string> knownPrivate_;
    // The code of the programs read so far, by id.
    std::map<std::string, std::vector<std::uint8_t>> programs_;
    std::mutex noncesMutex_;
};
