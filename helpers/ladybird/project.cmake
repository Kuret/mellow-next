# Inject one local target without patching Ladybird or making it a subproject.
function(mellow_probe_target)
    ladybird_utility(mellow-ladybird SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/probe.cpp" LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(mellow-ladybird ladybird)
endfunction()
cmake_language(DEFER CALL mellow_probe_target)
