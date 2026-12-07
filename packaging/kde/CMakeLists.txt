# Dolphin's thumbnailer plugin for KDE Frameworks 5 (tridithumbnail.cpp says
# why KF5 only). Built by packaging/deb/build.sh:
#   cmake -S packaging/kde -B build/kde && cmake --build build/kde
# installs to qt5/plugins/kf5/thumbcreator/, where KIO 5 looks.
cmake_minimum_required(VERSION 3.19)
project(tridithumbnail LANGUAGES CXX)

find_package(ECM 5.100 REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH})
include(KDEInstallDirs)
include(KDECMakeSettings)
include(KDECompilerSettings NO_POLICY_SCOPE)

find_package(Qt5 REQUIRED COMPONENTS Core Gui)
# KIO::ThumbnailCreator is from 5.100 on
find_package(KF5 5.100 REQUIRED COMPONENTS KIO CoreAddons)

# the MIME types are the .thumbnailer entry's, so the two never disagree
# (file(READ), not file(STRINGS): that one hands the ; back as \;)
file(READ ${CMAKE_CURRENT_SOURCE_DIR}/../../share/thumbnailers/tridi.thumbnailer entry)
string(REGEX MATCH "\nMimeType=([^\n]*[^;\n]);?\n" _ "${entry}")
set(mime_types "${CMAKE_MATCH_1}")
string(REPLACE ";" [[", "]] mime_types "${mime_types}")
configure_file(tridithumbnail.json.in ${CMAKE_CURRENT_BINARY_DIR}/tridithumbnail.json @ONLY)
# moc only warns on bad JSON and builds a plugin KIO never lists
file(READ ${CMAKE_CURRENT_BINARY_DIR}/tridithumbnail.json json)
string(JSON n ERROR_VARIABLE err LENGTH "${json}" KPlugin MimeTypes)
if(err OR n EQUAL 0)
    message(FATAL_ERROR "tridithumbnail.json: no MimeTypes (${err})")
endif()

kcoreaddons_add_plugin(tridithumbnail SOURCES tridithumbnail.cpp INSTALL_NAMESPACE "kf5/thumbcreator")
target_include_directories(tridithumbnail PRIVATE ${CMAKE_CURRENT_BINARY_DIR})
target_link_libraries(tridithumbnail KF5::KIOGui KF5::CoreAddons Qt5::Gui)
