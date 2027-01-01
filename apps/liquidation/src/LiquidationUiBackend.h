#ifndef LIQUIDATION_UI_BACKEND_H
#define LIQUIDATION_UI_BACKEND_H

#include <memory>

#include <QHash>
#include <QObject>
#include <QString>
#include <QStringList>
#include <QTimer>
#include <QVariantList>
#include <QVariantMap>

#include "rep_LiquidationUiBackend_source.h"

#include "WalletAccountModel.h"
#include "logos_module_context.h"

struct LogosModules;
class LiqNotes;
class LogosWalletProvider;
class OperationFlow;
class WalletController;

// Source-side implementation of the Liquidation UI view contract. Every read, amount and
// transaction is liquidation_module's. This adapter owns
// the wallet session, the order of the reads, and the one action that runs at a time.
// Runs as the core module liquidation_ui_backend ("backend": "module").
class LiquidationUiBackend : public LiquidationUiBackendSimpleSource,
                             public LogosModuleContext {
    Q_OBJECT
    Q_PROPERTY(WalletAccountModel* accountModel READ accountModel CONSTANT)

public:
    explicit LiquidationUiBackend(QObject* parent = nullptr);
    ~LiquidationUiBackend() override;

    // modules() is live from here: builds the wallet.
    void onContextReady() override;

    WalletAccountModel* accountModel() const;

    // How often to look for new blocks once all are read. Tests shorten it.
    int readMilliseconds = 10000;
    // How often to ask whether a proof is done.
    int proofMilliseconds = 2000;

public slots:
    QString createAccountPublic() override;
    QString createAccountPrivate() override;
    void refreshAccounts() override;
    void refreshBalances() override;
    QString getBalance(QString accountIdHex, bool isPublic) override;
    QString createNewDefault(QString password) override;
    QString createNew(QString configPath, QString storagePath, QString password) override;
    bool openExisting() override;
    bool openExistingWithPassword(QString password) override;
    void cancelSync() override;
    void disconnectWallet() override;
    bool setFeePayer(QString accountId) override;

    void refresh() override;
    QVariantMap previewAction(QVariantMap request) override;
    QVariantMap startAction(QVariantMap request) override;
    void dismissFlow() override;
    void stopWaiting() override;
    void dismissEarlier(QString recordId) override;
    void setRecordsAside() override;

private:
    void syncWalletState();
    void readOwnAccounts();
    // Reads some blocks, then the overview when it is due, then the token accounts. Never
    // twice at once: a module's answer lets other calls in.
    void read();
    bool readOverview();
    // The wallet's public holdings of "stablecoins", "collateral" or "protocolTokens".
    QVariantList holdingsOf(const QString& token) const;
    // False when the holdings are as before.
    bool readHoldings();
    // The same for the private accounts, which only the wallet can read.
    void readPrivateAccounts();
    bool isPrivate(const QString& id) const;
    // Who pays for what a private account sends: itself. Any public payer would be named beside
    // it. Empty when the wallet's chosen payer does.
    QString privatePayer(const QVariantMap& question) const;
    // The height from which on the overview includes the last settled transaction: -1 while the
    // signers are still where they were, 0 when nothing is awaited.
    int heightPastAwaited();
    void forgetAwaited();
    void showOutcome();
    QString recordKey() const;
    // Takes up a transaction that isn't settled. Until this has worked, nothing is sent.
    bool readRecords();
    void showEarlier(const QVariantMap& records);
    // Drops transactions the user stopped waiting for that can't go through any more.
    bool checkEarlier();
    QVariantMap signerNonces(const QVariantMap& context);
    void showFlow();
    // Why nothing can be submitted, or empty.
    QString submitBlocker() const;
    bool isBalanceUnread() const;
    // The same for the account the user chose, which the wallet replaces when it can't pay.
    // Why `payer` may not pay for a click that is under way, or empty.
    QString payerProblem(const QString& payer) const;
    QString chosenPayerProblem() const;
    // What the wallet last read for a public account; empty if it has no such account or no answer.
    QString publicBalance(const QString& id) const;
    bool isOpen() const;
    QVariantMap submit(const QString& kind, QVariantMap& context);
    // Waits while the wallet makes a proof and sends it, and gives what the module would have
    // answered to a public transaction. The app goes on meanwhile.
    QVariantMap waitForProof(const QString& id);
    static QVariantMap proofOutcome(const QVariantMap& status);
    // The same about a proof that an earlier run of the app started.
    QVariantMap resumeProof(const QString& id);

    // modules(), shared with the wallet provider. Set in onContextReady().
    LogosModules* m_logos = nullptr;
    std::unique_ptr<LogosWalletProvider> m_wallet;
    std::unique_ptr<WalletController> m_walletController;
    std::unique_ptr<OperationFlow> m_flow;
    std::unique_ptr<LiqNotes> m_notes;
    // What the flow was started with, or its record: the auction, the accounts, the balances.
    QVariantMap m_context;

    QTimer m_readTimer;
    bool m_reading = false;
    bool m_starting = false;
    // The wallet answers nothing while it makes a proof.
    bool m_proving = false;
    int m_provingSeconds = 0;
    // Counts what makes answers to earlier reads old.
    quint64 m_refreshes = 0;
    bool m_readAgain = false;
    qint64 m_overviewAt = 0;
    int m_overviewBlock = 0;

    // The signers' nonces at the last settled transaction, until a read is past them.
    QVariantMap m_awaited;
    int m_awaitedTries = 0;
    // The last settled action's accounts and what they held before it.
    QVariantMap m_settledContext;

    // recordKey() once the records under it were read.
    QString m_recordKey;
    QTimer m_recordsTimer;
    // The open wallet's storage, empty when none can be used.
    QString m_flowWallet;
    quint64 m_shownSession = 0;
    bool m_wasReady = false;
    // Base58 by the wallet's own spelling of an account.
    QHash<QString, QString> m_names;
};

#endif // LIQUIDATION_UI_BACKEND_H
