#pragma once

#include <functional>
#include <string>

#include <QMap>
#include <QStringList>
#include <QVariantMap>

// Test doubles for the generated module clients: one loan and one auction on a chain small
// enough to read, on which a test decides when transactions land and what the wallet answers.
// One stablecoin buys one unit of collateral, and is worth two protocol tokens.

namespace logos {
struct CallError {
    std::string code;
    std::string message;
    bool ok() const { return code.empty(); }
};
}

struct Timeout {
    int ms;
    explicit Timeout(int milliseconds = 20000) : ms(milliseconds) {}
};

struct FakeChain {
    struct Sent {
        QString kind;
        QVariantMap request;
        QMap<QString, int> signedAt;
        QString id;
    };
    // The loan of `debtor`, and the auction `lot` of another one.
    int loanCollateral = 300;
    int loanDebt = 100;
    int lotCollateral = 100;
    int lotDebt = 80;
    int liquidations = 0;
    int stablecoins = 1000;
    int collateral = 50;
    // The ledger, and what is left in its two auctions, `surplus<n>` and `debt<n>`, n from 1.
    int protocolTokens = 500;
    int badDebt = 0;
    int surplus = 0;
    int surplusLeft = 0;
    int debtLeft = 0;
    int surplusAuctions = 0;
    int debtAuctions = 0;
    QMap<QString, int> nonces;
    QList<Sent> pending;
    QMap<QString, QString> receipts;
    // Everything the wallet accepted, in order.
    QList<Sent> accepted;
    bool includeAtOnce = true;
    bool revertNext = false;
    // The chain took it, but the caller hears this instead of a transaction ID.
    QString lostAnswer;
    std::string callError;
    // The wallet takes longer than anyone waits, and sends it when wakeWallet() is called.
    bool walletIsSlow = false;
    QList<std::function<void()>> asleep;
    // The wallet refuses the next transaction with this, having sent nothing.
    QVariantMap refuseNext;
    // What other clients do just before the wallet sends.
    std::function<void()> beforeSend;
    bool down = false;
    int block = 100;
    int scanLeft = 0;
    // Why the next blocks can't be read.
    QString syncError;
    // How often the overview was asked for.
    int overviews = 0;
    // The overview shows the chain as it was when this was set.
    bool overviewIsOld = false;
    QVariantMap oldOverview;
    // The accounts can't be read, everything else can.
    bool accountsDown = false;
    // What the module answers for the next preview when its call timed out: nothing.
    int emptyPreviews = 0;
    // What happens while the module works on a call: preview, tested, nonces or status.
    std::function<void(const QString&)> during;
    // Accounts of the wallet that couldn't be read.
    QStringList unread;
    // The private account "secret", and the transaction that is being proven for it: how many
    // questions it still takes, and what comes of it instead of a transaction.
    int hiddenStablecoins = 0;
    bool hiddenReady = true;
    std::function<QVariantMap()> proving;
    int proofLeft = 0;
    int proofs = 0;
    QString proofFails;
    bool proofForgotten = false;
    // How many answers about a proof get lost.
    int proofSilence = 0;
    // What happens while the overview's answer is on its way.
    std::function<void()> duringOverview;

    static QVariantMap ok(QVariantMap result = {})
    {
        result[QStringLiteral("status")] = QStringLiteral("ok");
        result[QStringLiteral("error")] = QString();
        return result;
    }
    static QVariantMap failed(const char* error)
    {
        return { { QStringLiteral("status"), QStringLiteral("error") }, { QStringLiteral("error"), QLatin1String(error) } };
    }
    static QString of(const QVariantMap& request, const char* key) { return request.value(QLatin1String(key)).toString(); }

    int filled(int pay) const { return qMin(pay, qMin(lotDebt, lotCollateral)); }
    // Surplus, debt or collateral, by the name of the auction.
    static QString saleOf(const QVariantMap& request)
    {
        const QString id = of(request, "auctionId");
        return id.startsWith(QStringLiteral("surplus")) ? QStringLiteral("surplus")
            : id.startsWith(QStringLiteral("debt"))     ? QStringLiteral("debt") : QStringLiteral("collateral");
    }
    QVariantMap previewSystem(const QString& kind, const QVariantMap& request) const
    {
        QString refusal;
        QVariantMap result;
        const QString sale = kind == QStringLiteral("start") ? of(request, "kind") : saleOf(request);
        const bool isDebt = sale == QStringLiteral("debt");
        const int left = isDebt ? debtLeft : surplusLeft;
        const QString id = sale + QString::number((isDebt ? debtAuctions : surplusAuctions) + (kind == QStringLiteral("start") ? 1 : 0));
        if (kind == QStringLiteral("settle")) {
            if (badDebt == 0) refusal = QStringLiteral("no_bad_debt");
            return answer({ { QStringLiteral("settled"), QString::number(qMin(badDebt, surplus)) } }, refusal);
        }
        if (kind == QStringLiteral("start")) {
            if (left > 0) refusal = QStringLiteral("auction_open");
            else if (isDebt && badDebt < 50) refusal = QStringLiteral("bad_debt_too_small");
            else if (!isDebt && badDebt > 0) refusal = QStringLiteral("bad_debt_first");
            else if (!isDebt && surplus < 50) refusal = QStringLiteral("surplus_too_small");
            result[QStringLiteral("lot")] = QStringLiteral("50");
        } else if (left == 0 || id != of(request, "auctionId")) {
            refusal = QStringLiteral("auction_over");
        } else if (kind == QStringLiteral("close")) {
            result[QStringLiteral("returned")] = QString::number(left);
        } else {
            const int pay = of(request, "pay").toInt();
            const int paid = isDebt ? qMin(pay, left) : qMin(pay, 2 * left), bought = isDebt ? 2 * paid : paid / 2;
            if (qint64(bought) * pay < qint64(of(request, "minimumCollateral").toInt()) * paid) refusal = QStringLiteral("below_minimum");
            result = { { QStringLiteral("paid"), QString::number(paid) }, { QStringLiteral("collateral"), QString::number(bought) } };
        }
        result[QStringLiteral("auctionId")] = id;
        result[QStringLiteral("kind")] = sale;
        return answer(result, refusal);
    }
    static QVariantMap answer(QVariantMap result, const QString& refusal)
    {
        result[QStringLiteral("accepted")] = refusal.isEmpty();
        result[QStringLiteral("refusals")] = refusal.isEmpty() ? QVariantList()
            : QVariantList { QVariantMap { { QStringLiteral("code"), refusal } } };
        return ok(result);
    }
    static bool isSystem(const QString& kind, const QVariantMap& request)
    {
        return kind == QStringLiteral("settle") || kind == QStringLiteral("start") || kind == QStringLiteral("close")
            || (kind == QStringLiteral("bid") && saleOf(request) != QStringLiteral("collateral"));
    }
    void applySystem(const Sent& sent, const QVariantMap& done)
    {
        const bool isDebt = of(done, "kind") == QStringLiteral("debt");
        int& left = isDebt ? debtLeft : surplusLeft;
        if (sent.kind == QStringLiteral("settle")) {
            const int settled = qMin(badDebt, surplus);
            badDebt -= settled;
            surplus -= settled;
        } else if (sent.kind == QStringLiteral("start")) {
            left = 50;
            (isDebt ? badDebt : surplus) -= 50;
            ++(isDebt ? debtAuctions : surplusAuctions);
        } else if (sent.kind == QStringLiteral("close")) {
            (isDebt ? badDebt : surplus) += left;
            left = 0;
        } else {
            const int paid = of(done, "paid").toInt(), bought = of(done, "collateral").toInt();
            (isDebt ? stablecoins : protocolTokens) -= paid;
            (isDebt ? protocolTokens : stablecoins) += bought;
            left -= isDebt ? paid : bought;
        }
    }
    QVariantMap preview(const QString& kind, const QVariantMap& request) const
    {
        if (isSystem(kind, request)) return previewSystem(kind, request);
        QString refusal;
        QVariantMap result;
        if (kind == QStringLiteral("liquidate")) {
            if (loanDebt == 0) refusal = QStringLiteral("position_healthy");
            result = { { QStringLiteral("reward"), QString::number(loanCollateral / 20) },
                       { QStringLiteral("auctionId"), QStringLiteral("lot%1").arg(liquidations) } };
        } else if (kind == QStringLiteral("bid")) {
            const int pay = of(request, "pay").toInt(), paid = filled(pay);
            // The minimum is for all of `pay`; a part of it counts for a part.
            const int minimum = of(request, "minimumCollateral").toInt();
            if (lotDebt == 0) refusal = QStringLiteral("auction_over");
            else if (qint64(paid) * pay < qint64(minimum) * paid) refusal = QStringLiteral("below_minimum");
            result = { { QStringLiteral("paid"), QString::number(paid) }, { QStringLiteral("collateral"), QString::number(paid) },
                       { QStringLiteral("auctionId"), QStringLiteral("lot") }, { QStringLiteral("kind"), QStringLiteral("collateral") } };
        } else {
            if (lotDebt != 0) refusal = QStringLiteral("auction_running");
            else if (lotCollateral == 0) refusal = QStringLiteral("nothing_to_claim");
            if (kind != QStringLiteral("claim")) {
                refusal = kind == QStringLiteral("prepare") && hiddenReady ? QStringLiteral("holding_exists")
                    : kind == QStringLiteral("move") && of(request, "amount").toInt() > stablecoins ? QStringLiteral("insufficient_balance") : QString();
            }
            result = { { QStringLiteral("collateral"), QString::number(lotDebt == 0 ? lotCollateral : 0) },
                       { QStringLiteral("auctionId"), QStringLiteral("lot") }, { QStringLiteral("ownerId"), QStringLiteral("me") } };
        }
        return answer(result, refusal);
    }
    void apply(const Sent& sent)
    {
        ++block;
        for (auto signer = sent.signedAt.cbegin(); signer != sent.signedAt.cend(); ++signer)
            ++nonces[signer.key()];
        const QVariantMap done = preview(sent.kind, sent.request);
        const bool works = !revertNext && done.value(QStringLiteral("accepted")).toBool();
        revertNext = false;
        receipts[sent.id] = works ? QStringLiteral("applied") : QStringLiteral("reverted");
        if (!works) return;
        if (isSystem(sent.kind, sent.request)) {
            applySystem(sent, done);
        } else if (sent.kind == QStringLiteral("liquidate")) {
            collateral += loanCollateral / 20;
            loanDebt = loanCollateral = 0;
            ++liquidations;
        } else if (sent.kind == QStringLiteral("bid")) {
            const int paid = filled(of(sent.request, "pay").toInt());
            stablecoins -= paid;
            if (of(sent.request, "bidderId") == QStringLiteral("secret")) {
                stablecoins += paid;
                hiddenStablecoins -= paid;
            }
            collateral += paid;
            lotDebt -= paid;
            lotCollateral -= paid;
        } else if (sent.kind == QStringLiteral("prepare")) {
            hiddenReady = true;
        } else if (sent.kind == QStringLiteral("move")) {
            stablecoins -= of(sent.request, "amount").toInt();
            hiddenStablecoins += of(sent.request, "amount").toInt();
        } else {
            collateral += lotCollateral;
            lotCollateral = 0;
        }
    }
    void wakeWallet()
    {
        walletIsSlow = false;
        for (const auto& go : std::exchange(asleep, {})) go();
    }
    void includePending()
    {
        const QList<Sent> all = pending;
        pending.clear();
        for (const Sent& sent : all) apply(sent);
    }
    QVariantMap send(const QString& kind, const QVariantMap& request, logos::CallError* error)
    {
        if (down) return failed("submission_unknown");
        if (beforeSend) beforeSend();
        if (!refuseNext.isEmpty()) return std::exchange(refuseNext, {});
        if (walletIsSlow) {
            asleep << [this, kind, request] { send(kind, request, nullptr); };
            return failed("submission_unknown");
        }
        QMap<QString, int> signers { { of(request, "feePayerId"), 0 } };
        if (kind == QStringLiteral("bid")) signers[of(request, "bidderId")] = 0;
        if (kind == QStringLiteral("claim")) signers[QStringLiteral("me")] = 0;
        for (auto signer = signers.begin(); signer != signers.end(); ++signer)
            signer.value() = nonces.value(signer.key());
        for (const Sent& other : pending)
            for (auto signer = signers.cbegin(); signer != signers.cend(); ++signer)
                if (other.signedAt.value(signer.key(), -1) == signer.value()) return failed("submission_unknown");
        const Sent sent { kind, request, signers, QStringLiteral("tx%1").arg(accepted.size()) };
        accepted << sent;
        if (includeAtOnce) apply(sent);
        else pending << sent;
        if (!callError.empty() && error) {
            error->code = std::exchange(callError, {});
            return {};
        }
        if (!lostAnswer.isEmpty()) return failed(std::exchange(lostAnswer, {}).toLatin1().constData());
        QVariantMap result = preview(kind, request);
        result[QStringLiteral("transactionId")] = sent.id;
        return result;
    }
    // Proves it when a private account takes part, and sends it otherwise.
    QVariantMap proveOrSend(const QString& kind, const QVariantMap& request, logos::CallError* error)
    {
        bool hidden = false;
        for (const char* key : { "bidderId", "accountId", "toId", "fromId" })
            hidden = hidden || of(request, key) == QStringLiteral("secret");
        if (!hidden) return send(kind, request, error);
        ++proofs;
        proving = [this, kind, request] { return send(kind, request, nullptr); };
        return ok({ { QStringLiteral("proofId"), QStringLiteral("proof%1").arg(proofs) } });
    }
    QVariantMap proofStatus(const QString& id, logos::CallError* error)
    {
        if (proofSilence > 0) {
            --proofSilence;
            if (error) error->code = "timeout";
            return {};
        }
        if (proofForgotten || !proving || id != QStringLiteral("proof%1").arg(proofs)) return failed("proof_not_found");
        if (proofLeft-- > 0)
            return ok({ { QStringLiteral("state"), QStringLiteral("proving") }, { QStringLiteral("seconds"), 7 } });
        const auto finish = std::exchange(proving, nullptr);
        QVariantMap done = proofFails.isEmpty() ? finish() : failed(std::exchange(proofFails, {}).toLatin1().constData());
        done[QStringLiteral("state")] = done.contains(QStringLiteral("transactionId")) ? QStringLiteral("sent") : QStringLiteral("failed");
        return done;
    }
    QVariantMap overview() const
    {
        QVariantList loans;
        if (loanDebt > 0)
            loans << QVariantMap { { QStringLiteral("positionId"), QStringLiteral("debtor") }, { QStringLiteral("debt"), QString::number(loanDebt) } };
        return ok({ { QStringLiteral("block"), block }, { QStringLiteral("coverage"), QStringLiteral("complete") },
                    { QStringLiteral("loans"), loans },
                    { QStringLiteral("auctions"), QVariantList { QVariantMap { { QStringLiteral("auctionId"), QStringLiteral("lot") },
                        { QStringLiteral("debtLeft"), QString::number(lotDebt) }, { QStringLiteral("collateralLeft"), QString::number(lotCollateral) } } } },
                    { QStringLiteral("deployment"), QVariantMap { { QStringLiteral("collateralDefinitionId"), QStringLiteral("collateral") },
                                                                  { QStringLiteral("stablecoinDefinitionId"), QStringLiteral("stable") } } } });
    }
};

struct FakeLiquidationModule {
    FakeChain* chain;
    using Error = logos::CallError*;

    QStringList asked;

    QVariantMap programInfo() { return FakeChain::ok({ { QStringLiteral("programIdHex"), QStringLiteral("program") } }); }
    QVariantMap sync(const QVariantMap&, Error = nullptr, Timeout = Timeout())
    {
        if (chain->down) return FakeChain::failed("sequencer_unreachable");
        if (!chain->syncError.isEmpty()) return FakeChain::failed(chain->syncError.toLatin1().constData());
        const bool done = chain->scanLeft == 0;
        if (!done) --chain->scanLeft;
        return FakeChain::ok({ { QStringLiteral("upToDate"), done }, { QStringLiteral("lastBlock"), chain->block },
                               { QStringLiteral("scannedTo"), chain->block - chain->scanLeft }, { QStringLiteral("scanError"), QString() } });
    }
    QVariantMap overview(Error = nullptr, Timeout = Timeout())
    {
        if (chain->down) return FakeChain::failed("sequencer_unreachable");
        ++chain->overviews;
        const QVariantMap answer = chain->overviewIsOld ? chain->oldOverview : chain->overview();
        if (chain->duringOverview) std::exchange(chain->duringOverview, {})();
        return answer;
    }
    QVariantMap preview(const char* kind, const QVariantMap& request)
    {
        if (chain->down) return FakeChain::failed("sequencer_unreachable");
        if (chain->during) chain->during(request.contains(QStringLiteral("feePayerId")) ? QStringLiteral("tested") : QStringLiteral("preview"));
        if (chain->emptyPreviews > 0) {
            --chain->emptyPreviews;
            return {};
        }
        return chain->preview(QLatin1String(kind), request);
    }
    QVariantMap previewLiquidate(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("liquidate", r); }
    QVariantMap previewBid(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("bid", r); }
    QVariantMap previewClaim(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("claim", r); }
    QVariantMap liquidate(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->send(QStringLiteral("liquidate"), r, e); }
    QVariantMap placeBid(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->proveOrSend(QStringLiteral("bid"), r, e); }
    QVariantMap claimCollateral(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->proveOrSend(QStringLiteral("claim"), r, e); }
    QVariantMap previewPrepareHolding(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("prepare", r); }
    QVariantMap previewMoveTokens(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("move", r); }
    QVariantMap previewSettle(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("settle", r); }
    QVariantMap previewStartAuction(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("start", r); }
    QVariantMap previewCloseAuction(const QVariantMap& r, Error = nullptr, Timeout = Timeout()) { return preview("close", r); }
    QVariantMap settle(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->send(QStringLiteral("settle"), r, e); }
    QVariantMap startAuction(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->send(QStringLiteral("start"), r, e); }
    QVariantMap closeAuction(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->send(QStringLiteral("close"), r, e); }
    QVariantMap prepareHolding(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->proveOrSend(QStringLiteral("prepare"), r, e); }
    QVariantMap moveTokens(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->proveOrSend(QStringLiteral("move"), r, e); }
    QVariantMap proofStatus(const QVariantMap& r, Error e = nullptr, Timeout = Timeout()) { return chain->proofStatus(FakeChain::of(r, "proofId"), e); }
    QVariantMap privateHoldings(Error = nullptr, Timeout = Timeout())
    {
        if (chain->down) return FakeChain::failed("private_sync_failed");
        return FakeChain::ok({ { QStringLiteral("block"), chain->block }, { QStringLiteral("accounts"), QVariantList { QVariantMap {
            { QStringLiteral("id"), QStringLiteral("secret") }, { QStringLiteral("native"), QStringLiteral("5000") },
            { QStringLiteral("stablecoins"), chain->hiddenReady ? QVariant(QString::number(chain->hiddenStablecoins)) : QVariant() },
            { QStringLiteral("collateral"), QVariant() }, { QStringLiteral("protocolTokens"), QVariant() } } } } });
    }
    QVariantMap transactionStatus(const QVariantMap& request)
    {
        if (chain->down) return FakeChain::failed("sequencer_unreachable");
        return FakeChain::ok({ { QStringLiteral("transactionStatus"),
            chain->receipts.value(FakeChain::of(request, "transactionId"), QStringLiteral("pending")) } });
    }
    QVariantMap tokenHoldings(const QVariantMap&, Error = nullptr, Timeout = Timeout())
    {
        if (chain->down || chain->accountsDown) return FakeChain::failed("sequencer_unreachable");
        const auto holding = [](const char* id, int balance) {
            return QVariantList { QVariantMap { { QStringLiteral("id"), QLatin1String(id) },
                                                { QStringLiteral("balance"), QString::number(balance) } } };
        };
        return FakeChain::ok({ { QStringLiteral("stablecoins"), holding("purse", chain->stablecoins) },
                               { QStringLiteral("collateral"), holding("chest", chain->collateral) },
                               { QStringLiteral("protocolTokens"), holding("votes", chain->protocolTokens) },
                               { QStringLiteral("unreadAccounts"), chain->unread }, { QStringLiteral("block"), chain->block } });
    }
    QVariantMap accountNonces(const QVariantMap& request, Error = nullptr, Timeout = Timeout())
    {
        if (chain->down || chain->accountsDown) return FakeChain::failed("sequencer_unreachable");
        if (chain->during) chain->during(QStringLiteral("nonces"));
        QVariantMap nonces;
        for (const QVariant& id : request.value(QStringLiteral("accountIds")).toList())
            nonces[id.toString()] = QString::number(chain->nonces.value(id.toString()));
        return FakeChain::ok({ { QStringLiteral("nonces"), nonces }, { QStringLiteral("block"), chain->block } });
    }
};

struct FakeLezCore {
    FakeChain* chain;
    QString account_id_to_base58(const QString& id) { return QStringLiteral("spelled-") + id.left(4); }
};

struct LogosModules {
    FakeChain chain;
    FakeLezCore lez_core { &chain };
    FakeLiquidationModule liquidation_module { &chain };
};
