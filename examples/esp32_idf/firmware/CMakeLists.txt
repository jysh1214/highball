# The program in main/, as a project of ESP-IDF's (v6.1.1). build.sh, beside
# this file, builds it.
cmake_minimum_required(VERSION 3.22)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
# Only what main asks for, and what that needs: not the whole of ESP-IDF.
idf_build_set_property(MINIMAL_BUILD ON)
project(esp32_idf)
