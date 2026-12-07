// tridi's thumbnails in Dolphin on KDE Frameworks 5 (Kubuntu 24.04, Debian
// 12). KIO 5 doesn't read freedesktop .thumbnailer files (bugs.kde.org
// 402721); KIO 6.6 and later do, so on KDE 6 share/thumbnailers/ is enough
// and this plugin exists for KF5 only. It runs what that entry runs, `tridi
// thumb IN OUT SIZE`, and hands KIO the PNG. tridi reads the saved theme
// itself: KIO's thumbnail worker runs outside any sandbox.

#include <KIO/ThumbnailCreator>
#include <KPluginFactory>

#include <QImage>
#include <QProcess>
#include <QTemporaryDir>

#include <algorithm>

namespace {

// tridi stops waiting for a STEP file's solids after 15 s (tridi-step's
// THUMB_BUDGET): room to draw and write the PNG after that
constexpr int TIMEOUT_MS = 30000;

} // namespace

class TridiCreator : public KIO::ThumbnailCreator {
    Q_OBJECT
  public:
    TridiCreator(QObject *parent, const QVariantList &args) : KIO::ThumbnailCreator(parent, args) {}

    KIO::ThumbnailResult create(const KIO::ThumbnailRequest &request) override {
        // KIO copies a remote file to a local one first, unless it's too big
        if (!request.url().isLocalFile()) {
            return KIO::ThumbnailResult::fail();
        }
        QTemporaryDir dir;
        if (!dir.isValid()) {
            return KIO::ThumbnailResult::fail();
        }
        const QString out = dir.filePath(QStringLiteral("thumb.png"));
        const QSize target = request.targetSize();
        const int size = std::max({target.width(), target.height(), 1});
        QProcess tridi;
        tridi.setProcessChannelMode(QProcess::ForwardedErrorChannel);
        tridi.start(QStringLiteral("tridi"),
                    {QStringLiteral("thumb"), request.url().toLocalFile(), out, QString::number(size)});
        if (!tridi.waitForFinished(TIMEOUT_MS)) {
            tridi.kill();
            tridi.waitForFinished();
            return KIO::ThumbnailResult::fail();
        }
        if (tridi.exitStatus() != QProcess::NormalExit || tridi.exitCode() != 0) {
            return KIO::ThumbnailResult::fail();
        }
        const QImage image(out);
        return image.isNull() ? KIO::ThumbnailResult::fail() : KIO::ThumbnailResult::pass(image);
    }
};

K_PLUGIN_CLASS_WITH_JSON(TridiCreator, "tridithumbnail.json")

#include "tridithumbnail.moc"
