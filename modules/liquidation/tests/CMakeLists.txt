cmake_minimum_required(VERSION 3.14)
project(LiquidationModuleTests LANGUAGES CXX)

enable_testing()
include(LogosTest)

find_library(LIQUIDATION_FFI_LIBRARY
    NAMES liquidation_ffi
    PATHS "${CMAKE_CURRENT_SOURCE_DIR}/../lib"
    NO_DEFAULT_PATH
    REQUIRED)

logos_test(
    NAME liquidation_module_tests
    MODULE_SOURCES
        ../src/liquidation_module_impl.cpp
    TEST_SOURCES
        main.cpp
        liquidation_module_test.cpp
    EXTRA_INCLUDES
        ../src
        ../ffi/include
    EXTRA_LINK_LIBS
        ${LIQUIDATION_FFI_LIBRARY}
)
