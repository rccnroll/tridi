# run.sh's preview program, against KIO 5 or 6: -DQT_MAJOR_VERSION=5|6
cmake_minimum_required(VERSION 3.16)
project(preview LANGUAGES CXX)
set(QT_MAJOR_VERSION 6 CACHE STRING "5 for KDE Frameworks 5, 6 for 6")
set(CMAKE_AUTOMOC ON)
find_package(Qt${QT_MAJOR_VERSION} REQUIRED COMPONENTS Gui)
find_package(KF${QT_MAJOR_VERSION} REQUIRED COMPONENTS KIO)
add_executable(preview preview.cpp)
target_link_libraries(preview Qt${QT_MAJOR_VERSION}::Gui KF${QT_MAJOR_VERSION}::KIOGui KF${QT_MAJOR_VERSION}::KIOCore)
