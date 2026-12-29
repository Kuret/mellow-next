# Keep Ladybird as the top-level project. Only the Linux snapshot lab
# uses the additional WebContent message applied by ladybird-lab.sh.
function(mellow_probe_target)
    # A self-contained target with no command channel or supplied URL.
    # On macOS find the process bundle the same way upstream test-web does.
    ladybird_utility(mellow-ladybird-check SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/local.cpp" LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(mellow-ladybird-check ladybird)
    if(APPLE)
        add_dependencies(mellow-ladybird-check sign_ladybird_bundle)
        target_compile_definitions(mellow-ladybird-check PRIVATE LADYBIRD_BINARY_PATH="$<TARGET_FILE_DIR:ladybird>")
    elseif(WIN32)
        target_link_libraries(mellow-ladybird-check PRIVATE LibDevTools)
    endif()
    if(NOT CMAKE_SYSTEM_NAME STREQUAL "Linux" OR NOT DEFINED MELLOW_LADYBIRD_LINKED)
        return()
    endif()

    ladybird_utility(mellow-ladybird SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/probe.cpp" LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(mellow-ladybird ladybird)
    if(MELLOW_LADYBIRD_LINKED)
        # Only the later pin has a completion callback for js_console_input.
        set(target_script "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../crates/compare/src/target.js")
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${target_script}")
        file(READ "${target_script}" MELLOW_TARGET)
        configure_file("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/target.h.in" "${CMAKE_CURRENT_BINARY_DIR}/mellow_target.h" @ONLY)
        # A separate build loads the previous XPI. No runtime switch
        # can downgrade the extension in the current helper.
        ladybird_utility(mellow-ladybird-prior SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/probe.cpp" LIBS
            LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
        add_dependencies(mellow-ladybird-prior ladybird)
        target_compile_definitions(mellow-ladybird-prior PRIVATE MELLOW_PRIOR_UBLOCK=1)
        foreach(helper IN ITEMS mellow-ladybird mellow-ladybird-prior)
            target_include_directories(${helper} PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
            target_compile_definitions(${helper} PRIVATE MELLOW_LADYBIRD_LINKED=1)
            if(USE_VULKAN_DMABUF_IMAGES)
                target_link_libraries(${helper} PRIVATE Vulkan::Vulkan)
            endif()
        endforeach()
    else()
        target_compile_definitions(mellow-ladybird PRIVATE MELLOW_LADYBIRD_ALPHA=1)
    endif()
endfunction()
cmake_language(DEFER CALL mellow_probe_target)
