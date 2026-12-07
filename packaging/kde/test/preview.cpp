// preview OUTDIR FILE...: asks KIO for each file's thumbnail as Dolphin
// does (KIO::PreviewJob with Dolphin's default plugins) and saves it as
// OUTDIR/<name>.png. Prints the plugins on, then `ok NAME` or `failed NAME`
// per file; exits 1 if any failed. For run.sh, in a container with no
// desktop (QT_QPA_PLATFORM=offscreen).

#include <KFileItem>
#include <KIO/PreviewJob>

#include <QDir>
#include <QFileInfo>
#include <QGuiApplication>
#include <QPixmap>
#include <QTextStream>

int main(int argc, char **argv) {
    QGuiApplication app(argc, argv);
    QStringList args = app.arguments().mid(1);
    QTextStream out(stdout);
    if (args.size() < 2) {
        out << "usage: preview OUTDIR FILE...\n";
        return 64;
    }
    const QDir dir(args.takeFirst());
    KFileItemList items;
    for (const QString &f : args) {
        items << KFileItem(QUrl::fromLocalFile(QFileInfo(f).absoluteFilePath()));
    }
    const QStringList plugins = KIO::PreviewJob::defaultPlugins();
    out << "plugins: " << plugins.join(QLatin1Char(',')) << "\n";
    out.flush();

    auto *job = new KIO::PreviewJob(items, QSize(256, 256), &plugins);
    // STEP files are big: Dolphin's own size limit isn't what's tested here
    job->setIgnoreMaximumSize(true);
    int failed = 0;
    QObject::connect(job, &KIO::PreviewJob::gotPreview, [&](const KFileItem &item, const QPixmap &pixmap) {
        const QString name = item.name();
        pixmap.save(dir.filePath(name + QStringLiteral(".png")));
        out << "ok " << name << " " << pixmap.width() << "x" << pixmap.height() << "\n";
        out.flush();
    });
    QObject::connect(job, &KIO::PreviewJob::failed, [&](const KFileItem &item) {
        failed++;
        out << "failed " << item.name() << " (" << item.mimetype() << ")\n";
        out.flush();
    });
    QObject::connect(job, &KJob::result, &app, &QGuiApplication::quit);
    app.exec();
    return failed > 0 ? 1 : 0;
}
