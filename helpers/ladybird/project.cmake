# Keep Ladybird as the top-level project. Only the Linux snapshot lab
# uses the additional WebContent message applied by ladybird-lab.sh.
function(mellow_native_helper name source)
    ladybird_utility(${name} SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/${source}" ${ARGN} LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(${name} ladybird)
    if(APPLE)
        add_dependencies(${name} sign_ladybird_bundle)
        target_compile_definitions(${name} PRIVATE LADYBIRD_BINARY_PATH="$<TARGET_FILE_DIR:ladybird>")
    elseif(WIN32)
        target_link_libraries(${name} PRIVATE LibDevTools)
    endif()
endfunction()

function(mellow_probe_target)
    mellow_native_helper(mellow-ladybird-check local.cpp)
    # This additional target is built explicitly on the newer pin. It
    # accepts no page content, profile, extension or destination URL.
    set(root "${CMAKE_CURRENT_FUNCTION_LIST_DIR}")
    set(target_script "${root}/../../crates/compare/src/target.js")
    set(target_words "${root}/../../crates/compare/src/words.json")
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${target_script}" "${target_words}")
    file(READ "${target_script}" MELLOW_TARGET)
    file(READ "${target_words}" MELLOW_WORDS)
    configure_file("${root}/target.h.in" "${CMAKE_CURRENT_BINARY_DIR}/mellow_target.h" @ONLY)
    set(asset "${CMAKE_CURRENT_BINARY_DIR}/mellow_guide.h")
    add_custom_command(OUTPUT "${asset}"
        COMMAND "${Python3_EXECUTABLE}" "${root}/guide.py" "${asset}"
        DEPENDS "${root}/guide.py" "${root}/guide-policy.txt" "${root}/guide-check.html" "${root}/example.html" "${root}/../../artwork/stillwater.jpg" VERBATIM)
    mellow_native_helper(mellow-ladybird-guide guide.cpp "${asset}")
    set_target_properties(mellow-ladybird-guide PROPERTIES EXCLUDE_FROM_ALL TRUE)
    target_include_directories(mellow-ladybird-guide PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
    target_compile_definitions(mellow-ladybird-guide PRIVATE MELLOW_LADYBIRD_LINKED=1 MELLOW_LADYBIRD_GUIDE=1)

    if(NOT CMAKE_SYSTEM_NAME STREQUAL "Linux" OR NOT DEFINED MELLOW_LADYBIRD_LINKED)
        return()
    endif()

    ladybird_utility(mellow-ladybird SOURCES "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/probe.cpp" LIBS
        LibMain LibGfx LibIPC LibURL LibWebCommon LibWebView)
    add_dependencies(mellow-ladybird ladybird)
    if(MELLOW_LADYBIRD_LINKED)
        # Only the later pin has a completion callback for js_console_input.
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
