# Inject one local target without patching Ladybird or making it a subproject.
function(mellow_probe_target)
    ladybird_utility(mellow-ladybird SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/probe.cpp" LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(mellow-ladybird ladybird)
    if(MELLOW_LADYBIRD_LINKED)
        # Only the later pin has a completion callback for js_console_input.
        set(target_script "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../crates/compare/src/target.js")
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${target_script}")
        file(READ "${target_script}" MELLOW_TARGET)
        configure_file("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/target.h.in" "${CMAKE_CURRENT_BINARY_DIR}/mellow_target.h" @ONLY)
        target_include_directories(mellow-ladybird PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
        target_compile_definitions(mellow-ladybird PRIVATE MELLOW_LADYBIRD_LINKED=1)
    endif()
endfunction()
cmake_language(DEFER CALL mellow_probe_target)
