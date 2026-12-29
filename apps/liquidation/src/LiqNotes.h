#ifndef LIQ_NOTES_H
#define LIQ_NOTES_H

#include <functional>

#include <QString>
#include <QVariantMap>

// The file with the notes about sent transactions on this device: what a restart must know.
// All running copies of the app and all its wallets share it. What a note may say and who may
// change it is OperationRecords' rule; this is the file, its lock and its keys.
//
// The first line says how many follow, so that a file that was cut off is noticed. Each of
// the others has the notes of one key, and can be read without them.
//
// Not knowing of a transaction is not the same as there being none. So every failure has a
// code, and the app sends nothing while there is one: records_unread, records_denied,
// records_damaged, records_busy, not_recorded or aside_failed.
class LiqNotes {
public:
    explicit LiqNotes(QString file) : m_file(std::move(file)) {}

    const QString& file() const { return m_file; }

    // One key for a wallet, a program and a network, however they are spelled. Empty while
    // one of them isn't known.
    static QString key(const QString& walletFile, const QString& program, const QString& address);

    // Fills in what is under the key, or says why it can't. Damage anywhere in the file may
    // be this key's.
    QString read(const QString& key, QVariantMap& records) const;
    // Changes it for all running copies at once. Empty if it was written.
    QString change(const QString& key, const std::function<void(QVariantMap&)>& change) const;
    // OperationFlow::Calls::save. The context's recordKey is the key.
    QString save(const QVariantMap& context, const QVariantMap& record) const;
    // Keeps a damaged file under another name, and starts a new one with what can be read.
    QString setAside() const;

private:
    QString m_file;
};

#endif // LIQ_NOTES_H
