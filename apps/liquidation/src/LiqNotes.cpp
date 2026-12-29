#include "LiqNotes.h"

#include <QCryptographicHash>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLockFile>
#include <QMap>
#include <QSaveFile>
#include <QUrl>

#include <memory>

#include "OperationRecords.h"

namespace {

constexpr int LOCK_MILLISECONDS = 5000;
const QString NOTES_KEY = QStringLiteral("key");
const QString NOTES_COUNT = QStringLiteral("notes");

using Notes = QMap<QString, QVariantMap>;

QString text(const QVariantMap& map, const char* key)
{
    return map.value(QLatin1String(key)).toString();
}

// Held while the notes change: several copies of the app may run.
std::unique_ptr<QLockFile> lockOf(const QString& path)
{
    QFileInfo(path).absoluteDir().mkpath(QStringLiteral("."));
    return std::make_unique<QLockFile>(path + QStringLiteral(".lock"));
}

// Fills in all that can be read. If that isn't everything, says why.
QString readNotes(const QString& path, Notes& notes)
{
    notes.clear();
    QFile file(path);
    const QFileInfo folder(QFileInfo(path).absolutePath());
    if (folder.exists() && !(folder.isReadable() && folder.isExecutable()))
        return QStringLiteral("records_denied");
    if (!file.exists())
        return {};
    if (!file.open(QIODevice::ReadOnly))
        return QStringLiteral("records_denied");
    const QList<QByteArray> lines = file.readAll().split('\n');
    if (file.error() != QFileDevice::NoError)
        return QStringLiteral("records_unread");
    const QVariant count = QJsonDocument::fromJson(lines.first()).object().toVariantMap().value(NOTES_COUNT);
    bool complete = count.isValid();
    for (const QByteArray& line : lines.mid(1)) {
        if (line.isEmpty())
            continue;
        QVariantMap records = QJsonDocument::fromJson(line).object().toVariantMap();
        const QString key = records.take(NOTES_KEY).toString();
        if (key.isEmpty() || !OperationRecords::keepValid(records))
            complete = false;
        if (!key.isEmpty() && !records.isEmpty())
            notes[key] = records;
    }
    return complete && count.toInt() == notes.size() ? QString() : QStringLiteral("records_damaged");
}

// Written beside the old file and then put in its place: never half a file. If it fails,
// the old one is as it was.
bool replaceFile(const QString& path, const QByteArray& text)
{
    QSaveFile file(path);
    return file.open(QIODevice::WriteOnly) && file.write(text) == text.size() && file.commit();
}

bool writeNotes(const QString& path, const Notes& notes)
{
    const auto line = [](const QVariantMap& map) {
        return QJsonDocument(QJsonObject::fromVariantMap(map)).toJson(QJsonDocument::Compact) + '\n';
    };
    QByteArray text = line({ { NOTES_COUNT, int(notes.size()) } });
    for (auto entry = notes.cbegin(); entry != notes.cend(); ++entry) {
        QVariantMap records = entry.value();
        records[NOTES_KEY] = entry.key();
        text += line(records);
    }
    return replaceFile(path, text);
}

// One spelling for a sequencer's address, so that a record is found again.
QString networkName(const QString& address)
{
    const QUrl url = QUrl::fromUserInput(address.trimmed());
    QString host = url.host().toLower();
    if (host.isEmpty())
        return {};
    if (host == QStringLiteral("localhost") || host == QStringLiteral("::1"))
        host = QStringLiteral("127.0.0.1");
    const QString scheme = url.scheme().toLower();
    QString path = url.path();
    while (path.endsWith(QLatin1Char('/')))
        path.chop(1);
    return QStringLiteral("%1://%2:%3%4").arg(scheme, host)
        .arg(url.port(scheme == QStringLiteral("https") ? 443 : 80)).arg(path);
}

} // namespace

QString LiqNotes::key(const QString& walletFile, const QString& program, const QString& address)
{
    const QString network = networkName(address);
    if (walletFile.isEmpty() || program.isEmpty() || network.isEmpty())
        return {};
    const QString file = QFileInfo(walletFile).canonicalFilePath();
    const QString wallet = file.isEmpty() ? QDir::cleanPath(walletFile) : file;
    const QString chain = QStringList { wallet, program, network }.join(QLatin1Char('\n'));
    return QString::fromLatin1(QCryptographicHash::hash(chain.toUtf8(), QCryptographicHash::Sha256).toHex());
}

QString LiqNotes::read(const QString& key, QVariantMap& records) const
{
    if (key.isEmpty())
        return QStringLiteral("records_unread");
    Notes notes;
    const QString problem = readNotes(m_file, notes);
    records = notes.value(key);
    return problem;
}

QString LiqNotes::change(const QString& key, const std::function<void(QVariantMap&)>& change) const
{
    if (key.isEmpty())
        return QStringLiteral("records_unread");
    const auto lock = lockOf(m_file);
    if (!lock->tryLock(LOCK_MILLISECONDS))
        return lock->error() == QLockFile::LockFailedError ? QStringLiteral("records_busy")
                                                           : QStringLiteral("not_recorded");
    Notes notes;
    if (const QString problem = readNotes(m_file, notes); !problem.isEmpty())
        return problem;
    const QVariantMap before = notes.value(key);
    QVariantMap records = before;
    change(records);
    OperationRecords::forgetStopped(records);
    if (records == before)
        return {};
    if (records.isEmpty())
        notes.remove(key);
    else
        notes[key] = records;
    return writeNotes(m_file, notes) ? QString() : QStringLiteral("not_recorded");
}

QString LiqNotes::save(const QVariantMap& context, const QVariantMap& record) const
{
    QString refusal;
    const QString problem = change(text(context, "recordKey"), [&](QVariantMap& records) {
        refusal = OperationRecords::save(records, context, record);
    });
    return problem.isEmpty() ? refusal : problem;
}

QString LiqNotes::setAside() const
{
    const auto lock = lockOf(m_file);
    if (!lock->tryLock(LOCK_MILLISECONDS))
        return lock->error() == QLockFile::LockFailedError ? QStringLiteral("records_busy")
                                                           : QStringLiteral("aside_failed");
    // Again now: another copy of the app may have done this, and sent something since.
    Notes readable;
    if (readNotes(m_file, readable) != QStringLiteral("records_damaged"))
        return {};
    // The damaged file stays in place, and keeps blocking, until there is a copy of it and
    // a new one with all that can still be read: a transaction that is known stays known.
    QFile damaged(m_file);
    if (!damaged.open(QIODevice::ReadOnly))
        return QStringLiteral("aside_failed");
    const QByteArray text = damaged.readAll();
    if (damaged.error() != QFileDevice::NoError)
        return QStringLiteral("aside_failed");
    damaged.close();
    const QString copy = QStringLiteral("%1.damaged-%2").arg(m_file).arg(QDateTime::currentMSecsSinceEpoch());
    if (!replaceFile(copy, text))
        return QStringLiteral("aside_failed");
    if (!writeNotes(m_file, readable)) {
        QFile::remove(copy);
        return QStringLiteral("aside_failed");
    }
    return {};
}
