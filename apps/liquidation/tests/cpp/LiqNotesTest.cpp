#include "LiqNotes.h"
#include "OperationRecords.h"

#include <QFile>
#include <QTemporaryDir>
#include <QtTest>

namespace {

QVariantMap record(const QString& id, const QString& key = QStringLiteral("k"))
{
    return { { QStringLiteral("kind"), QStringLiteral("bid") }, { QStringLiteral("ownerId"), QStringLiteral("lot") },
             { QStringLiteral("context"), QVariantMap { { QStringLiteral("recordId"), id }, { QStringLiteral("recordKey"), key } } },
             { QStringLiteral("steps"), QVariantList { QVariantMap { { QStringLiteral("name"), QStringLiteral("bid") } } } },
             { QStringLiteral("current"), 0 },
             { QStringLiteral("before"), QVariantMap { { QStringLiteral("payer"), QStringLiteral("1") } } } };
}
QVariantMap contextOf(const QVariantMap& record) { return record.value(QStringLiteral("context")).toMap(); }

} // namespace

class LiqNotesTest : public QObject {
    Q_OBJECT

private slots:
    void init() { folder = std::make_unique<QTemporaryDir>(); }

    void keepsOneOpenTransactionForAKey()
    {
        const LiqNotes notes(path());
        const QVariantMap first = record(QStringLiteral("1"));
        QCOMPARE(notes.save(contextOf(first), first), QString());
        // What another running copy sends meets the first one's.
        const QVariantMap second = record(QStringLiteral("2"));
        QCOMPARE(LiqNotes(path()).save(contextOf(second), second), QStringLiteral("records_taken"));
        QCOMPARE(LiqNotes(path()).save(contextOf(second), {}), QString());
        QCOMPARE(open(), QStringLiteral("1"));
        // Another wallet has its own.
        const QVariantMap other = record(QStringLiteral("3"), QStringLiteral("other"));
        QCOMPARE(notes.save(contextOf(other), other), QString());
        QCOMPARE(open(), QStringLiteral("1"));
        QCOMPARE(notes.save(contextOf(first), {}), QString());
        QCOMPARE(open(), QString());
    }

    void aDamagedFileBlocksUntilItIsSetAside()
    {
        const LiqNotes notes(path());
        for (const char* id : { "1", "2" }) {
            const QVariantMap one = record(QLatin1String(id), QLatin1String(id));
            QCOMPARE(notes.save(contextOf(one), one), QString());
        }
        QFile file(path());
        QVERIFY(file.open(QIODevice::ReadWrite));
        const QByteArray whole = file.readAll();
        QVERIFY(file.resize(whole.size() - 40));
        file.close();
        QVariantMap records;
        QCOMPARE(notes.read(QStringLiteral("1"), records), QStringLiteral("records_damaged"));
        const QVariantMap more = record(QStringLiteral("3"));
        QCOMPARE(notes.save(contextOf(more), more), QStringLiteral("records_damaged"));
        QCOMPARE(notes.setAside(), QString());
        // What could still be read is still known.
        QCOMPARE(notes.read(QStringLiteral("1"), records), QString());
        QVERIFY(records.contains(QStringLiteral("open")));
        QCOMPARE(QDir(folder->path()).entryList({ QStringLiteral("*.damaged-*") }).size(), 1);
    }

    void aKeyIsTheSameForOneNetworkHoweverItIsSpelled()
    {
        const auto key = [](const char* address) {
            return LiqNotes::key(QStringLiteral("/w"), QStringLiteral("p"), QLatin1String(address));
        };
        QCOMPARE(key("http://localhost:3040/"), key("http://127.0.0.1:3040"));
        QCOMPARE(key("https://Net.example"), key("https://net.example:443/"));
        QVERIFY(key("https://net.example") != key("http://net.example"));
        QCOMPARE(key(""), QString());
        QVariantMap records;
        QCOMPARE(LiqNotes(path()).read({}, records), QStringLiteral("records_unread"));
    }

private:
    QString path() const { return folder->filePath(QStringLiteral("notes")); }
    QString open() const
    {
        QVariantMap records;
        if (!LiqNotes(path()).read(QStringLiteral("k"), records).isEmpty())
            return QStringLiteral("?");
        return OperationRecords::id(records.value(QStringLiteral("open")).toMap());
    }
    std::unique_ptr<QTemporaryDir> folder;
};

QTEST_GUILESS_MAIN(LiqNotesTest)
#include "LiqNotesTest.moc"
