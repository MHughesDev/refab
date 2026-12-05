# Refab overlay (P1-15): find_package(LAPACK) resolves to OpenBLAS's LAPACK.
# BLA_VENDOR and BLA_STATIC: https://cmake.org/cmake/help/latest/module/FindLAPACK.html
set(BLA_VENDOR OpenBLAS)
set(BLA_STATIC OFF)
_find_package(${ARGS})
unset(BLA_VENDOR)
unset(BLA_STATIC)
