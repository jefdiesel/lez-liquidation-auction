#include "LiquidationUiBackend.h"

#include "LogosWalletProvider.h"
#include "OperationFlow.h"
#include "WalletController.h"
#include "logos_sdk.h"

#include <QFile>
#include <QSettings>
#include <QTemporaryDir>
#include <QtTest>

#include <memory>

// The real backend, wallet controller and notes on a small fake chain. Every case is about
// money: what is sent, how often, and what the user is told about it.
extern bool walletBalancesUnread;
extern QString walletUnreadAccount;
extern QString walletPoorAccount;
extern bool walletHasPrivate;

namespace {

QString text(const QVariantMap& map, const char* key) { return map.value(QLatin1String(key)).toString(); }

struct App {
    explicit App(LogosModules& modules)
    {
        backend = std::make_unique<LiquidationUiBackend>();
        backend->readMilliseconds = 30;
        backend->proofMilliseconds = 10;
        backend->setModules(&modules);
        backend->onContextReady();
        // Shorter waits than the user's.
        auto* flow = backend->findChild<OperationFlow*>();
        flow->pollMilliseconds = 10;
        flow->patienceMilliseconds = 300;
    }
    void ready() { QTRY_VERIFY(backend->holdingsRead()); }
    QString state() const { return text(backend->flow(), "state"); }
    QString error() const { return text(backend->flow(), "error"); }
    QVariantMap bid(int pay, int minimum) const
    {
        return { { QStringLiteral("action"), QStringLiteral("bid") }, { QStringLiteral("auctionId"), QStringLiteral("lot") },
                 { QStringLiteral("bidderId"), QStringLiteral("purse") }, { QStringLiteral("collateralToId"), QStringLiteral("chest") },
                 { QStringLiteral("pay"), QString::number(pay) }, { QStringLiteral("minimumCollateral"), QString::number(minimum) } };
    }
    QVariantMap privateBid(int pay, int minimum) const
    {
        QVariantMap request = bid(pay, minimum);
        request[QStringLiteral("bidderId")] = QStringLiteral("secret");
        request[QStringLiteral("changeToId")] = QStringLiteral("purse");
        return request;
    }
    static QVariantMap liquidation()
    {
        return { { QStringLiteral("action"), QStringLiteral("liquidate") }, { QStringLiteral("positionId"), QStringLiteral("debtor") },
                 { QStringLiteral("rewardToId"), QStringLiteral("chest") } };
    }
    static QVariantMap claim()
    {
        return { { QStringLiteral("action"), QStringLiteral("claim") }, { QStringLiteral("auctionId"), QStringLiteral("lot") },
                 { QStringLiteral("toId"), QStringLiteral("chest") } };
    }
    static QVariantMap systemBid(const char* auction, const char* from, const char* to, int pay, int minimum)
    {
        return { { QStringLiteral("action"), QStringLiteral("bid") }, { QStringLiteral("auctionId"), QLatin1String(auction) },
                 { QStringLiteral("bidderId"), QLatin1String(from) }, { QStringLiteral("collateralToId"), QLatin1String(to) },
                 { QStringLiteral("pay"), QString::number(pay) }, { QStringLiteral("minimumCollateral"), QString::number(minimum) } };
    }
    static QVariantMap settling() { return { { QStringLiteral("action"), QStringLiteral("settle") } }; }
    static QVariantMap starting(const char* kind)
    {
        return { { QStringLiteral("action"), QStringLiteral("start") }, { QStringLiteral("kind"), QLatin1String(kind) } };
    }
    static QVariantMap closing(const char* auction)
    {
        return { { QStringLiteral("action"), QStringLiteral("close") }, { QStringLiteral("auctionId"), QLatin1String(auction) } };
    }
    // What the page sends when the user presses the button under a preview.
    QVariantMap agreed(QVariantMap request)
    {
        request[QStringLiteral("earlier")] = int(backend->earlierTransactions().size());
        QVariantMap shown = backend->previewAction(request);
        shown[QStringLiteral("fee")] = QVariantMap { { QStringLiteral("maximum"), QStringLiteral("900") } };
        request[QStringLiteral("shown")] = shown;
        return request;
    }
    QVariantMap press(const QVariantMap& request) { return backend->startAction(agreed(request)); }
    void dismissEarlier() { backend->dismissEarlier(text(backend->earlierTransactions().value(0).toMap(), "recordId")); }

    std::unique_ptr<LiquidationUiBackend> backend;
};

} // namespace

// What the first transaction the user stopped waiting for has come to.
QString settled(const App& app) { return text(app.backend->earlierTransactions().value(0).toMap(), "settled"); }

class LiquidationUiBackendTest : public QObject {
    Q_OBJECT

private slots:
    void init()
    {
        folder = std::make_unique<QTemporaryDir>();
        QSettings::setPath(QSettings::NativeFormat, QSettings::UserScope, folder->path());
        qputenv("XDG_CONFIG_HOME", folder->path().toUtf8());
        walletBalancesUnread = false;
        walletUnreadAccount.clear();
        walletPoorAccount.clear();
        walletHasPrivate = false;
    }

    void aBidIsSentOnceWithTheMinimumTheUserSaw()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(modules.chain.accepted.size(), 1);
        const QVariantMap sent = modules.chain.accepted.first().request;
        QCOMPARE(text(sent, "minimumCollateral"), QStringLiteral("49"));
        QCOMPARE(text(sent, "feePayerId"), QStringLiteral("payer"));
        QCOMPARE(sent.size(), 7);
        const QVariantMap agreed { { QStringLiteral("maximumFee"), QStringLiteral("900") } };
        QCOMPARE(sent.value(QStringLiteral("agreed")).toMap(), agreed);
        QTRY_COMPARE(text(app.backend->outcome(), "stablecoins"), QStringLiteral("-50"));
        QCOMPARE(text(app.backend->outcome(), "collateral"), QStringLiteral("+50"));
        QCOMPARE(app.backend->behindId(), QString());
    }

    void surplusIsPaidForWithProtocolTokens()
    {
        LogosModules modules;
        modules.chain.surplusLeft = 50;
        modules.chain.surplusAuctions = 1;
        App app(modules);
        app.ready();
        QTRY_COMPARE(text(app.backend->protocolTokenHoldings().value(0).toMap(), "id"), QStringLiteral("votes"));
        QCOMPARE(text(app.press(App::systemBid("surplus1", "votes", "purse", 40, 20)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(text(app.backend->flow(), "auctionKind"), QStringLiteral("surplus"));
        QTRY_COMPARE(text(app.backend->outcome(), "protocolTokens"), QStringLiteral("-40"));
        QCOMPARE(text(app.backend->outcome(), "stablecoins"), QStringLiteral("+20"));
        QCOMPARE(text(app.backend->outcome(), "auctionKind"), QStringLiteral("surplus"));
        QVERIFY(!app.backend->outcome().contains(QStringLiteral("collateral")));
    }

    void debtIsCoveredWithStablecoins()
    {
        LogosModules modules;
        modules.chain.debtLeft = 50;
        modules.chain.debtAuctions = 1;
        App app(modules);
        app.ready();
        // More than is left: the rest comes back.
        QCOMPARE(text(app.press(App::systemBid("debt1", "purse", "votes", 80, 160)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QTRY_COMPARE(text(app.backend->outcome(), "stablecoins"), QStringLiteral("-50"));
        QCOMPARE(text(app.backend->outcome(), "protocolTokens"), QStringLiteral("+100"));
        QCOMPARE(modules.chain.debtLeft, 0);
    }

    void theLedgersStepsAreSentAsTheyWereShown_data()
    {
        QTest::addColumn<QVariantMap>("request");
        QTest::addColumn<QString>("owner");
        QTest::addColumn<QString>("auction");
        QTest::newRow("settle") << App::settling() << "ledger" << "";
        QTest::newRow("start a debt auction") << App::starting("debt") << "debt" << "debt1";
        QTest::newRow("close a surplus auction") << App::closing("surplus3") << "surplus3" << "surplus3";
    }
    void theLedgersStepsAreSentAsTheyWereShown()
    {
        QFETCH(QVariantMap, request);
        QFETCH(QString, owner);
        QFETCH(QString, auction);
        LogosModules modules;
        modules.chain.badDebt = 90;
        modules.chain.surplus = 30;
        modules.chain.surplusAuctions = 3;
        modules.chain.surplusLeft = 20;
        App app(modules);
        app.ready();
        QCOMPARE(text(app.press(request), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(modules.chain.accepted.size(), 1);
        QCOMPARE(modules.chain.accepted.first().kind, text(request, "action"));
        QCOMPARE(text(app.backend->flow(), "ownerId"), owner);
        QCOMPARE(text(app.backend->flow(), "auctionId"), auction);
        const QVariantMap sent = modules.chain.accepted.first().request;
        QCOMPARE(text(sent, "feePayerId"), QStringLiteral("payer"));
        const QVariantMap agreed = sent.value(QStringLiteral("agreed")).toMap();
        QCOMPARE(text(agreed, "maximumFee"), QStringLiteral("900"));
        QCOMPARE(text(agreed, "auctionId"), auction);
        // The module refuses a field it doesn't know.
        QVERIFY(!sent.contains(QStringLiteral("action")) && !sent.contains(QStringLiteral("shown")));
        QVERIFY(!agreed.contains(QStringLiteral("reward")) && !agreed.contains(QStringLiteral("collateral")));
        // No balance of the wallet's has anything to do with it.
        QTest::qWait(100);
        QVERIFY(!app.backend->outcome().contains(QStringLiteral("stablecoins")));
    }

    void anotherAuctionThanTheOneShownIsNotStartedOrClosed()
    {
        LogosModules modules;
        modules.chain.badDebt = 200;
        App app(modules);
        app.ready();
        // Somebody else starts one, and it is over before the click.
        const QVariantMap request = app.agreed(App::starting("debt"));
        modules.chain.debtAuctions = 1;
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("preview_changed"));
        modules.chain.debtLeft = 50;
        const QVariantMap close = app.agreed(App::closing("debt1"));
        modules.chain.debtAuctions = 2;
        QCOMPARE(text(app.backend->startAction(close), "error"), QStringLiteral("preview_changed"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void anActionNobodyKnowsIsNotTakenForAnother()
    {
        LogosModules modules;
        modules.chain.lotDebt = 0;
        App app(modules);
        app.ready();
        QVariantMap request = App::claim();
        request[QStringLiteral("action")] = QStringLiteral("seize");
        QCOMPARE(text(app.backend->previewAction(request), "error"), QStringLiteral("bad_request"));
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("bad_request"));
        QCOMPARE(text(app.backend->previewAction({ { QStringLiteral("action"), QStringLiteral("start") } }), "error"), QStringLiteral("bad_request"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void aBidWithoutAMinimumIsNeverSent()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QVariantMap request = app.agreed(app.bid(50, 49));
        request.remove(QStringLiteral("minimumCollateral"));
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("bad_request"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void someoneElsesBidShrinksThisOne()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.includeAtOnce = false;
        QCOMPARE(text(app.press(app.bid(80, 80)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(modules.chain.pending.size(), 1);
        modules.chain.lotDebt -= 30;
        modules.chain.lotCollateral -= 30;
        modules.chain.includePending();
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QTRY_COMPARE(text(app.backend->outcome(), "stablecoins"), QStringLiteral("-50"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void someoneElsesBidThatEndsTheAuctionCostsTheFeeOnly()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.includeAtOnce = false;
        QCOMPARE(text(app.press(app.bid(80, 80)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(modules.chain.pending.size(), 1);
        modules.chain.lotDebt = 0;
        modules.chain.includePending();
        QTRY_COMPARE(app.state(), QStringLiteral("failed"));
        QCOMPARE(app.error(), QStringLiteral("transaction_reverted"));
        QCOMPARE(modules.chain.stablecoins, 1000);
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    // The module compares these again right before the wallet sends it.
    void whatWasShownGoesAlongToTheModule()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QVariantMap request = app.agreed(App::liquidation());
        QCOMPARE(text(app.backend->startAction(request), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        const QVariantMap agreed { { QStringLiteral("maximumFee"), QStringLiteral("900") },
            { QStringLiteral("auctionId"), QStringLiteral("lot0") }, { QStringLiteral("reward"), QStringLiteral("15") } };
        QCOMPARE(modules.chain.accepted.first().request.value(QStringLiteral("agreed")).toMap(), agreed);
        // A fee that nobody was shown is not agreed to.
        request = app.agreed(app.bid(50, 49));
        QVariantMap shown = request.value(QStringLiteral("shown")).toMap();
        shown.remove(QStringLiteral("fee"));
        request[QStringLiteral("shown")] = shown;
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("preview_changed"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void aFeeAboveTheOneShownIsNotPaid()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        for (const char* error : { "fee_rose", "preview_changed" }) {
            modules.chain.refuseNext = FakeChain::failed(error);
            QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
            QTRY_COMPARE(app.state(), QStringLiteral("failed"));
            QCOMPARE(app.error(), QStringLiteral("not_sent:") + QLatin1String(error));
        }
        QCOMPARE(modules.chain.accepted.size(), 0);
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
    }

    void aLoanSomeoneElseLiquidatedIsNotTriedAgain()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        // Between the preview and the click.
        const QVariantMap request = app.agreed(App::liquidation());
        modules.chain.loanDebt = 0;
        QVariantMap answer = app.backend->startAction(request);
        QCOMPARE(text(answer, "error"), QStringLiteral("preview_changed"));
        QVERIFY(!answer.value(QStringLiteral("preview")).toMap().value(QStringLiteral("accepted")).toBool());
        QCOMPARE(modules.chain.accepted.size(), 0);
        // The same account borrowed again: another loan than the one that was shown.
        modules.chain.loanDebt = 100;
        modules.chain.liquidations = 1;
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("preview_changed"));
        // And one that would now pay a smaller reward.
        modules.chain.liquidations = 0;
        modules.chain.loanCollateral = 200;
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("preview_changed"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void aLoanRepaidWhileTheTransactionWaitsCostsTheFeeOnly()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.includeAtOnce = false;
        QCOMPARE(text(app.press(App::liquidation()), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(modules.chain.pending.size(), 1);
        modules.chain.loanDebt = 0;
        modules.chain.includePending();
        QTRY_COMPARE(app.state(), QStringLiteral("failed"));
        QCOMPARE(app.error(), QStringLiteral("transaction_reverted"));
        QCOMPARE(modules.chain.collateral, 50);
        QCOMPARE(modules.chain.liquidations, 0);
        // It is over: nothing is kept, and nothing is sent again.
        QTest::qWait(100);
        QCOMPARE(modules.chain.accepted.size(), 1);
        QCOMPARE(app.backend->earlierTransactions().size(), 0);
    }

    void aRefusalBeforeSendingNamesTheRuleAndLeavesNothingBehind()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QVariantMap refusal = FakeChain::failed("refused");
        refusal[QStringLiteral("refusals")] = QVariantList { QVariantMap { { QStringLiteral("code"), QStringLiteral("fee_payer_short") } } };
        modules.chain.refuseNext = refusal;
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("failed"));
        QCOMPARE(app.error(), QStringLiteral("not_sent:fee_payer_short"));
        QCOMPARE(modules.chain.accepted.size(), 0);
        // After the node had it, the app can't say that nothing was sent.
        refusal[QStringLiteral("handedOver")] = true;
        modules.chain.refuseNext = refusal;
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("failed"));
        QCOMPARE(app.error(), QStringLiteral("not_taken:fee_payer_short"));
        // And it doesn't stand in the way.
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void aLostAnswerIsNeverSentTwice_data()
    {
        QTest::addColumn<bool>("callFails");
        QTest::newRow("the wallet doesn't know") << false;
        QTest::newRow("the call to the module fails") << true;
    }
    void aLostAnswerIsNeverSentTwice()
    {
        QFETCH(bool, callFails);
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.includeAtOnce = false;
        if (callFails)
            modules.chain.callError = "timeout";
        else
            modules.chain.lostAnswer = QStringLiteral("submission_unknown");
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("unknown"));
        QCOMPARE(text(app.press(app.bid(50, 49)), "error"), QStringLiteral("operation_unresolved"));
        // It lands after all. Without an id only the nonces tell.
        modules.chain.includePending();
        QTRY_COMPARE((++modules.chain.block, app.state()), QStringLiteral("failed"));
        QCOMPARE(app.error(), QStringLiteral("outcome_unreadable"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    // The wallet goes on after the app has given up on its answer, and sends it then.
    void aSendThatComesAfterItsAnswerWasDueIsNeverDoubled_data()
    {
        QTest::addColumn<QString>("action");
        QTest::addColumn<bool>("restart");
        for (const char* action : { "liquidate", "bid", "claim" }) {
            QTest::addRow("%s", action) << QString::fromLatin1(action) << false;
            QTest::addRow("%s, the app is restarted", action) << QString::fromLatin1(action) << true;
        }
    }
    void aSendThatComesAfterItsAnswerWasDueIsNeverDoubled()
    {
        QFETCH(QString, action);
        QFETCH(bool, restart);
        LogosModules modules;
        FakeChain& chain = modules.chain;
        if (action == QStringLiteral("claim")) chain.lotDebt = 0;
        chain.includeAtOnce = false;
        chain.walletIsSlow = true;
        auto app = std::make_unique<App>(modules);
        app->ready();
        const auto press = [&] {
            return app->press(action == QStringLiteral("bid") ? app->bid(50, 49)
                    : action == QStringLiteral("claim") ? App::claim() : App::liquidation());
        };
        QCOMPARE(text(press(), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app->state(), QStringLiteral("unknown"));
        QCOMPARE(app->error(), QStringLiteral("submission_unknown"));
        // Nothing is on its way yet, and the app doesn't take that for an answer.
        QCOMPARE(chain.accepted.size(), 0);
        QCOMPARE(chain.asleep.size(), 1);
        chain.block += 5;
        QCOMPARE(text(press(), "error"), QStringLiteral("operation_unresolved"));
        if (restart) {
            app.reset();
            app = std::make_unique<App>(modules);
            QTRY_COMPARE(app->state(), QStringLiteral("unknown"));
            QCOMPARE(text(press(), "error"), QStringLiteral("operation_unresolved"));
        }
        chain.wakeWallet();
        QCOMPARE(chain.accepted.size(), 1);
        QCOMPARE(text(press(), "error"), QStringLiteral("operation_unresolved"));
        chain.includePending();
        QTRY_COMPARE((++chain.block, app->state()), QStringLiteral("failed"));
        QCOMPARE(app->error(), QStringLiteral("outcome_unreadable"));
        QCOMPARE(chain.accepted.size(), 1);
        QCOMPARE(chain.asleep.size(), 0);
    }

    void aRestartRemembersWhatIsPending()
    {
        LogosModules modules;
        {
            App app(modules);
            app.ready();
            modules.chain.includeAtOnce = false;
            QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
            QTRY_COMPARE(modules.chain.pending.size(), 1);
        }
        // Even while the network is away.
        modules.chain.down = true;
        App app(modules);
        QTRY_COMPARE(app.state(), QStringLiteral("unknown"));
        QCOMPARE(app.error(), QStringLiteral("restored"));
        QCOMPARE(text(app.backend->flow(), "auctionId"), QStringLiteral("lot"));
        QCOMPARE(text(app.press(app.bid(50, 49)), "error"), QStringLiteral("operation_unresolved"));
        modules.chain.down = false;
        modules.chain.includePending();
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QTRY_COMPARE(text(app.backend->outcome(), "collateral"), QStringLiteral("+50"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void oneTheUserStoppedWaitingForStaysKnown()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.includeAtOnce = false;
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_VERIFY(app.backend->flow().value(QStringLiteral("canStopWaiting")).toBool());
        app.backend->stopWaiting();
        QCOMPARE(app.state(), QString());
        QCOMPARE(app.backend->earlierTransactions().size(), 1);
        // A click that wasn't told about it sends nothing.
        QVariantMap request = app.agreed(app.bid(50, 49));
        request[QStringLiteral("earlier")] = 0;
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("earlier_waiting"));
        // Once it lands the user has to see that before anything else is sent.
        modules.chain.includePending();
        QTRY_COMPARE(settled(app), QStringLiteral("applied"));
        QCOMPARE(text(app.press(app.bid(50, 49)), "error"), QStringLiteral("earlier_settled"));
        QCOMPARE(modules.chain.accepted.size(), 1);
        app.dismissEarlier();
        QCOMPARE(app.backend->earlierTransactions().size(), 0);
    }

    void aLateSendTheUserStoppedWaitingForIsShownBeforeTheNextClick_data()
    {
        QTest::addColumn<bool>("shownFirst");
        QTest::addColumn<bool>("restart");
        QTest::newRow("the page knows before the click") << true << false;
        QTest::newRow("the click finds it out") << false << false;
        QTest::newRow("the app is restarted before the click") << true << true;
    }
    void aLateSendTheUserStoppedWaitingForIsShownBeforeTheNextClick()
    {
        QFETCH(bool, shownFirst);
        QFETCH(bool, restart);
        LogosModules modules;
        FakeChain& chain = modules.chain;
        auto app = std::make_unique<App>(modules);
        app->ready();
        chain.includeAtOnce = false;
        chain.walletIsSlow = true;
        QCOMPARE(text(app->press(app->bid(30, 29)), "status"), QStringLiteral("ok"));
        QTRY_VERIFY(app->backend->flow().value(QStringLiteral("canStopWaiting")).toBool());
        app->backend->stopWaiting();
        QCOMPARE(app->backend->earlierTransactions().size(), 1);
        QCOMPARE(settled(*app), QString());
        // What the page would send now, had it not heard of anything new.
        const QVariantMap click = app->agreed(app->bid(30, 29));
        chain.wakeWallet();
        chain.includePending();
        chain.includeAtOnce = true;
        ++chain.block;
        if (shownFirst)
            QTRY_COMPARE(settled(*app), QStringLiteral("moved"));
        if (restart) {
            app.reset();
            app = std::make_unique<App>(modules);
            app->ready();
        }
        QCOMPARE(text(shownFirst ? app->press(app->bid(30, 29)) : app->backend->startAction(click), "error"),
                 QStringLiteral("earlier_settled"));
        QCOMPARE(settled(*app), QStringLiteral("moved"));
        QCOMPARE(app->backend->earlierTransactions().value(0).toMap().value(QStringLiteral("followed")).toBool(), false);
        QCOMPARE(chain.accepted.size(), 1);
        // Only once the user has seen it.
        app->dismissEarlier();
        QCOMPARE(app->backend->earlierTransactions().size(), 0);
        QCOMPARE(text(app->press(app->bid(30, 29)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app->state(), QStringLiteral("done"));
        QCOMPARE(chain.accepted.size(), 2);
    }

    void aLaterTransactionMakesItUnclearWhichOneWentThrough()
    {
        LogosModules modules;
        FakeChain& chain = modules.chain;
        App app(modules);
        app.ready();
        chain.walletIsSlow = true;
        QCOMPARE(text(app.press(app.bid(30, 29)), "status"), QStringLiteral("ok"));
        QTRY_VERIFY(app.backend->flow().value(QStringLiteral("canStopWaiting")).toBool());
        app.backend->stopWaiting();
        // The wallet never sent it. The user was told that it may still come, and goes on.
        chain.asleep.clear();
        chain.walletIsSlow = false;
        QCOMPARE(text(app.press(app.bid(30, 29)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QTRY_COMPARE(settled(app), QStringLiteral("moved"));
        QCOMPARE(app.backend->earlierTransactions().value(0).toMap().value(QStringLiteral("followed")).toBool(), true);
        QCOMPARE(chain.accepted.size(), 1);
    }

    void anOutageIsNotAnEmptyWallet()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.down = true;
        QTRY_VERIFY(!app.backend->overviewError().isEmpty());
        QTest::qWait(100);
        QCOMPARE(app.backend->stablecoinHoldings().size(), 1);
        QCOMPARE(app.backend->overview().value(QStringLiteral("loans")).toList().size(), 1);
        QVERIFY(text(app.press(app.bid(50, 49)), "status") != QStringLiteral("ok"));
        // The network is half back: blocks come, and accounts don't.
        modules.chain.accountsDown = true;
        modules.chain.down = false;
        QTRY_VERIFY(!app.backend->holdingsError().isEmpty());
        QCOMPARE(app.backend->stablecoinHoldings().size(), 1);
        modules.chain.accountsDown = false;
        QTRY_VERIFY(app.backend->holdingsError().isEmpty());
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void aWalletWhoseAccountsWereNeverReadIsNotEmptyEither()
    {
        LogosModules modules;
        modules.chain.accountsDown = true;
        App app(modules);
        QTRY_VERIFY(!app.backend->holdingsError().isEmpty());
        QVERIFY(!app.backend->holdingsRead());
        modules.chain.accountsDown = false;
        QTRY_VERIFY(app.backend->holdingsRead());
    }

    void aCallThatTimesOutBeforeSendingSentNothing()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        const QVariantMap request = app.agreed(app.bid(50, 49));
        modules.chain.emptyPreviews = 1;
        const QVariantMap answer = app.backend->startAction(request);
        QCOMPARE(text(answer, "status"), QStringLiteral("error"));
        QCOMPARE(text(answer, "error"), QStringLiteral("backend_error"));
        QCOMPARE(app.state(), QString());
        QCOMPARE(modules.chain.accepted.size(), 0);
        QCOMPARE(text(app.backend->startAction(request), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void anOlderAnswerNeverReplacesNewerNumbers()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        // While an overview from before it is on its way, somebody else's bid lands and the
        // page asks again.
        bool seen = false;
        connect(app.backend.get(), &LiquidationUiBackend::overviewChanged, this, [&] {
            const QVariantMap lot = app.backend->overview().value(QStringLiteral("auctions")).toList().value(0).toMap();
            if (text(lot, "debtLeft") == QStringLiteral("50")) seen = true;
            else QVERIFY(!seen);
        });
        bool asked = false;
        QVariantMap late;
        modules.chain.duringOverview = [&] {
            late = modules.chain.overview();
            modules.chain.lotDebt = 50;
            ++modules.chain.block;
            asked = true;
            app.backend->refresh();
        };
        QSignalSpy shown(app.backend.get(), &LiquidationUiBackend::overviewChanged);
        QTRY_VERIFY(asked);
        QTRY_VERIFY(seen);
        // The late answer was dropped, not shown first.
        QCOMPARE(shown.size(), 1);
    }

    void theChosenPayerIsNeverReplacedSilently()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QVERIFY(app.backend->setFeePayer(QStringLiteral("other")));
        const QVariantMap request = app.agreed(app.bid(50, 49));
        walletUnreadAccount = QStringLiteral("other");
        app.backend->refreshBalances();
        // The wallet names the other account now.
        QTRY_COMPARE(app.backend->feePayerId(), QStringLiteral("payer"));
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("fee_payer_unread"));
        walletUnreadAccount.clear();
        QTRY_COMPARE(app.backend->feePayerId(), QStringLiteral("other"));
        // Nor one that was changed after the user looked.
        QVERIFY(app.backend->setFeePayer(QStringLiteral("payer")));
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("preview_changed"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void aChosenPayerThatRanOutIsNotReplacedEither()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QVERIFY(app.backend->setFeePayer(QStringLiteral("other")));
        walletPoorAccount = QStringLiteral("other");
        app.backend->refreshBalances();
        QTRY_COMPARE(app.backend->feePayerId(), QStringLiteral("payer"));
        // Also when the page was filled in after that.
        QVariantMap request = app.agreed(app.bid(50, 49));
        QCOMPARE(text(app.backend->startAction(request), "error"), QStringLiteral("fee_payer_short"));
        request[QStringLiteral("test")] = true;
        QCOMPARE(text(app.backend->previewAction(request), "feeError"), QStringLiteral("fee_payer_short"));
        QCOMPARE(modules.chain.accepted.size(), 0);
        // Another choice settles it.
        QVERIFY(app.backend->setFeePayer(QStringLiteral("payer")));
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void thePayerIsTheOneShownThroughoutTheClick_data()
    {
        QTest::addColumn<QString>("when");
        QTest::addColumn<bool>("unread");
        for (const char* when : { "preview", "nonces" }) {
            QTest::addRow("%s, unread", when) << QString::fromLatin1(when) << true;
            QTest::addRow("%s, another choice", when) << QString::fromLatin1(when) << false;
        }
    }
    void thePayerIsTheOneShownThroughoutTheClick()
    {
        QFETCH(QString, when);
        QFETCH(bool, unread);
        LogosModules modules;
        App app(modules);
        app.ready();
        const QVariantMap request = app.agreed(app.bid(50, 49));
        QCOMPARE(text(request.value(QStringLiteral("shown")).toMap(), "feePayerId"), QStringLiteral("payer"));
        // The balance is lost, or the user chooses again, while the click waits for an answer.
        bool changed = false;
        modules.chain.during = [&](const QString& call) {
            if (changed || call != when) return;
            changed = true;
            if (unread) walletUnreadAccount = QStringLiteral("payer");
            else QVERIFY(app.backend->setFeePayer(QStringLiteral("other")));
            app.backend->refreshBalances();
        };
        const QVariantMap answer = app.backend->startAction(request);
        if (text(answer, "status") == QStringLiteral("ok"))
            QTRY_COMPARE(app.state(), QStringLiteral("failed"));
        QVERIFY(changed);
        QTest::qWait(50);
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void aPreviewNamesThePayerItWasTriedWith()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.during = [&](const QString& call) {
            if (call == QStringLiteral("tested")) app.backend->setFeePayer(QStringLiteral("other"));
        };
        QVariantMap request = app.bid(50, 49);
        request[QStringLiteral("test")] = true;
        QCOMPARE(text(app.backend->previewAction(request), "feePayerId"), QStringLiteral("payer"));
    }

    void anAccountThatCantBeReadLeavesTheOthersUsable()
    {
        LogosModules modules;
        modules.chain.unread = QStringList { QStringLiteral("other") };
        App app(modules);
        app.ready();
        QCOMPARE(app.backend->property("holdingsUnread").toInt(), 1);
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        modules.chain.unread.clear();
        QTRY_COMPARE(app.backend->property("holdingsUnread").toInt(), 0);
    }

    void balancesNobodyReadAreNotAMissingFeePayer()
    {
        walletBalancesUnread = true;
        LogosModules modules;
        App app(modules);
        app.ready();
        QCOMPARE(text(app.press(app.bid(50, 49)), "error"), QStringLiteral("fee_payer_unread"));
        walletBalancesUnread = false;
        QTRY_COMPARE(app.backend->feePayerId(), QStringLiteral("payer"));
        QCOMPARE(modules.chain.accepted.size(), 0);
    }

    void theNumbersSayWhenTheyAreFromBeforeTheTransaction()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.oldOverview = modules.chain.overview();
        modules.chain.overviewIsOld = true;
        QCOMPARE(text(app.press(app.bid(50, 49)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(app.backend->behindId(), QStringLiteral("lot"));
        QTest::qWait(60);
        QVERIFY(app.backend->outcome().isEmpty());
        modules.chain.overviewIsOld = false;
        QTRY_COMPARE(app.backend->behindId(), QString());
        QTRY_COMPARE(text(app.backend->outcome(), "stablecoins"), QStringLiteral("-50"));
    }

    void theOwnerClaimsTheRest()
    {
        LogosModules modules;
        modules.chain.lotDebt = 0;
        App app(modules);
        app.ready();
        QTRY_VERIFY(app.backend->ownAccounts().contains(QStringLiteral("me")));
        QCOMPARE(text(app.press(App::claim()), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QTRY_COMPARE(text(app.backend->outcome(), "collateral"), QStringLiteral("+100"));
        QCOMPARE(text(app.press(App::claim()), "error"), QStringLiteral("preview_changed"));
        QCOMPARE(modules.chain.accepted.size(), 1);
    }

    void theListFillsWhileBlocksAreLeftToRead()
    {
        LogosModules modules;
        modules.chain.scanLeft = 5;
        App app(modules);
        QTRY_COMPARE(app.backend->overview().value(QStringLiteral("loans")).toList().size(), 1);
        QTRY_VERIFY(app.backend->scan().value(QStringLiteral("upToDate")).toBool());
    }

    void whatWasFoundStaysUpToDateWhenABlockCannotBeRead()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.syncError = QStringLiteral("block_unavailable");
        modules.chain.block = 140;
        modules.chain.lotDebt = 33;
        app.backend->refresh();
        QTRY_COMPARE(app.backend->overview().value(QStringLiteral("block")).toInt(), 140);
        QCOMPARE(app.backend->overviewError(), QString());
        QCOMPARE(text(app.backend->scan(), "scanError"), QStringLiteral("block_unavailable"));
        QVERIFY(!app.backend->scan().value(QStringLiteral("upToDate")).toBool());
        // Neither can be read: the numbers are old.
        modules.chain.down = true;
        app.backend->refresh();
        QTRY_COMPARE(app.backend->overviewError(), QStringLiteral("sequencer_unreachable"));
        QCOMPARE(app.backend->overview().value(QStringLiteral("block")).toInt(), 140);
        modules.chain.down = false;
        modules.chain.syncError.clear();
        app.backend->refresh();
        QTRY_COMPARE(text(app.backend->scan(), "scanError"), QString());
        QCOMPARE(app.backend->overviewError(), QString());
    }

    void aNodeThatIsBehindDoesNotReplaceNewerNumbers()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        modules.chain.oldOverview = modules.chain.overview();
        modules.chain.oldOverview[QStringLiteral("behind")] = true;
        modules.chain.block = 140;
        app.backend->refresh();
        QTRY_COMPARE(app.backend->overview().value(QStringLiteral("block")).toInt(), 140);
        modules.chain.overviewIsOld = true;
        const int before = modules.chain.overviews;
        app.backend->refresh();
        QTRY_VERIFY(modules.chain.overviews > before + 1);
        QCOMPARE(app.backend->overview().value(QStringLiteral("block")).toInt(), 140);
        QCOMPARE(app.backend->overviewError(), QString());
        // A network that started over has an earlier block too, and nothing is behind it.
        modules.chain.oldOverview[QStringLiteral("behind")] = false;
        app.backend->refresh();
        QTRY_COMPARE(app.backend->overview().value(QStringLiteral("block")).toInt(), 100);
    }

    void aPrivateBidIsProvenThenSentOnce()
    {
        walletHasPrivate = true;
        // Nobody else could pay, and it doesn't matter: a private bid pays its own fee.
        walletPoorAccount = QStringLiteral("payer");
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenStablecoins = 500;
        App app(modules);
        app.ready();
        QTRY_VERIFY(app.backend->privateRead());
        chain.proofLeft = 8;
        QStringList seconds;
        QStringList refused;
        int read = 0;
        QObject::connect(app.backend.get(), &LiquidationUiBackend::flowChanged, app.backend.get(), [&] {
            if (const QString now = text(app.backend->flow(), "provingSeconds"); !now.isEmpty()) seconds << now;
        });
        QTimer::singleShot(40, app.backend.get(), [&] {
            // The app is usable meanwhile, but sends nothing else.
            read = chain.overviews;
            refused << text(app.backend->startAction(app.bid(10, 10)), "error");
        });
        QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(refused, QStringList { QStringLiteral("operation_running") });
        QVERIFY(seconds.contains(QStringLiteral("7")));
        QVERIFY(chain.overviews > read && read > 0);
        QCOMPARE(chain.proofs, 1);
        QCOMPARE(chain.accepted.size(), 1);
        const QVariantMap sent = chain.accepted.first().request;
        QCOMPARE(text(sent, "feePayerId"), QStringLiteral("secret"));
        QCOMPARE(text(sent, "changeToId"), QStringLiteral("purse"));
        QCOMPARE(text(sent, "minimumCollateral"), QStringLiteral("55"));
        QCOMPARE(chain.hiddenStablecoins, 440);
        QVERIFY(text(app.backend->flow(), "provingSeconds").isEmpty());
    }

    void aProofThatSentNothingSaysSo()
    {
        walletHasPrivate = true;
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenStablecoins = 500;
        App app(modules);
        app.ready();
        QTRY_VERIFY(app.backend->privateRead());
        const std::pair<const char*, const char*> cases[] = {
            { "would_revert", "not_sent:refused_after_proof" },
            { "fee_payer_short", "not_sent:fee_payer_short" },
            { "wallet_submission_failed", "wallet_submission_failed" },
        };
        for (const auto& [answer, shown] : cases) {
            chain.proofLeft = 2;
            chain.proofFails = QLatin1String(answer);
            QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
            QTRY_COMPARE(app.state(), QStringLiteral("failed"));
            QCOMPARE(app.error(), QLatin1String(shown));
            app.backend->dismissFlow();
        }
        QVERIFY(chain.accepted.isEmpty());
        // A few lost answers are not the end of a proof.
        chain.proofSilence = 5;
        QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(chain.accepted.size(), 1);
    }

    void aProofNobodyKnowsAboutMayHaveBeenSent()
    {
        walletHasPrivate = true;
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenStablecoins = 500;
        App app(modules);
        app.ready();
        QTRY_VERIFY(app.backend->privateRead());
        chain.proofForgotten = true;
        QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("unknown"));
        QCOMPARE(app.error(), QStringLiteral("submission_unknown"));
        QCOMPARE(text(app.press(app.privateBid(60, 55)), "error"), QStringLiteral("operation_unresolved"));
        QCOMPARE(chain.proofs, 1);
    }

    void anAppClosedDuringAProofSendsNothingTwice()
    {
        walletHasPrivate = true;
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenStablecoins = 500;
        {
            App app(modules);
            app.ready();
            QTRY_VERIFY(app.backend->privateRead());
            chain.proofLeft = 1000000;
            QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
            QTimer::singleShot(80, qApp, [&] { app.backend.reset(); });
            QTRY_VERIFY(!app.backend);
        }
        QCOMPARE(chain.proofs, 1);
        chain.proving = nullptr;
        // The next start finds the note, sends nothing by itself, and lets the user go on later.
        App next(modules);
        QTRY_COMPARE(next.state(), QStringLiteral("unknown"));
        QCOMPARE(next.error(), QStringLiteral("restored"));
        QVERIFY(chain.accepted.isEmpty());
        next.ready();
        QTRY_VERIFY(next.backend->privateRead());
        QCOMPARE(text(next.press(next.privateBid(60, 55)), "error"), QStringLiteral("operation_unresolved"));
        QTRY_VERIFY(next.backend->flow().value(QStringLiteral("canStopWaiting")).toBool());
        // Nothing of it was sent, and after enough blocks the app says so by itself.
        QVERIFY(!next.backend->flow().value(QStringLiteral("untouched")).toBool());
        chain.block += 20;
        next.backend->findChild<OperationFlow*>()->limitMilliseconds = 300;
        QTRY_VERIFY(next.backend->flow().value(QStringLiteral("untouched")).toBool());
        next.backend->stopWaiting();
        QTRY_COMPARE(int(next.backend->earlierTransactions().size()), 1);
        chain.proofLeft = 0;
        QCOMPARE(text(next.press(next.privateBid(60, 55)), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(next.state(), QStringLiteral("done"));
        QCOMPARE(chain.accepted.size(), 1);
    }

    // Only the app was closed: the module went on with the proof, and sends it.
    void aProofThatGoesOnWithoutTheAppIsFoundAgain()
    {
        walletHasPrivate = true;
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenStablecoins = 500;
        for (const bool fails : { false, true }) {
            {
                App app(modules);
                app.ready();
                QTRY_VERIFY(app.backend->privateRead());
                chain.proofLeft = 1000000;
                QCOMPARE(text(app.press(app.privateBid(60, 55)), "status"), QStringLiteral("ok"));
                QTimer::singleShot(80, qApp, [&] { app.backend.reset(); });
                QTRY_VERIFY(!app.backend);
            }
            App next(modules);
            QTRY_COMPARE(next.error(), QStringLiteral("still_working"));
            QVERIFY(!next.backend->flow().value(QStringLiteral("canStopWaiting")).toBool());
            if (fails)
                chain.proofFails = QStringLiteral("would_revert");
            chain.proofLeft = 0;
            QTRY_COMPARE(next.state(), fails ? QStringLiteral("failed") : QStringLiteral("done"));
            QCOMPARE(next.error(), fails ? QStringLiteral("not_sent:refused_after_proof") : QString());
            QCOMPARE(chain.accepted.size(), 1);
        }
        QCOMPARE(chain.proofs, 2);
    }

    // The page looks for the new one among the private accounts, which are in base58.
    void aNewPrivateAccountIsNamedAsInTheList()
    {
        LogosModules modules;
        App app(modules);
        app.ready();
        QCOMPARE(app.backend->createAccountPrivate(), QStringLiteral("spelled-aaaa"));
    }

    void aPrivateAccountIsPreparedAndFilled()
    {
        walletHasPrivate = true;
        LogosModules modules;
        FakeChain& chain = modules.chain;
        chain.hiddenReady = false;
        App app(modules);
        app.ready();
        QTRY_VERIFY(app.backend->privateRead());
        const QVariantMap prepare { { QStringLiteral("action"), QStringLiteral("prepare") },
                                    { QStringLiteral("accountId"), QStringLiteral("secret") }, { QStringLiteral("asset"), QStringLiteral("stablecoins") } };
        QCOMPARE(text(app.press(prepare), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QVERIFY(chain.hiddenReady);
        const QVariantMap move { { QStringLiteral("action"), QStringLiteral("move") }, { QStringLiteral("fromId"), QStringLiteral("purse") },
                                 { QStringLiteral("toId"), QStringLiteral("secret") }, { QStringLiteral("asset"), QStringLiteral("stablecoins") },
                                 { QStringLiteral("amount"), QStringLiteral("300") } };
        QCOMPARE(text(app.backend->previewAction(move), "payerBalance"), QStringLiteral("99999999999"));
        QCOMPARE(text(app.press(move), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(text(chain.accepted.last().request, "feePayerId"), QStringLiteral("payer"));
        QTRY_COMPARE(text(app.backend->privateAccounts().first().toMap(), "stablecoins"), QStringLiteral("300"));
        // What it sends itself, it pays itself.
        QVariantMap out = move;
        out[QStringLiteral("fromId")] = QStringLiteral("secret");
        out[QStringLiteral("toId")] = QStringLiteral("purse");
        QCOMPARE(text(app.press(out), "status"), QStringLiteral("ok"));
        QTRY_COMPARE(app.state(), QStringLiteral("done"));
        QCOMPARE(text(chain.accepted.last().request, "feePayerId"), QStringLiteral("secret"));
    }

private:
    std::unique_ptr<QTemporaryDir> folder;
};

QTEST_GUILESS_MAIN(LiquidationUiBackendTest)
#include "LiquidationUiBackendTest.moc"
