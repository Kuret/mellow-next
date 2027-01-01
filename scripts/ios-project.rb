# frozen_string_literal: true

# Convert a copy of the development project to a script-free, Xcode-only
# build. Preserve the target's ID so the checked-in shared scheme still works.
require "fileutils"
require "pathname"
require "xcodeproj"

source = Pathname.new("ios")
output = Pathname.new(ARGV.fetch(0)).expand_path
name = "MellowNext.xcodeproj"
project = Xcodeproj::Project.open(source + name)
target = project.targets.find { |t| t.name == "MellowNext" }
tests = project.targets.find { |t| t.name == "MellowSimulatorTests" }
abort "Unexpected Xcode targets." unless project.targets.length == 2 &&
  target&.symbol_type == :application && tests&.symbol_type == :ui_test_bundle
phases = target.shell_script_build_phases
abort "Unexpected script phase." unless phases.map(&:name) == ["Build shared Rust session"]
phases.first.remove_from_project

FileUtils.cp_r(source + "MellowNext", output)
FileUtils.cp_r(source + "SimulatorTests", output)
FileUtils.mkdir_p(output + "Resources")
external = %w[
  crates/session/src/site-icon.js helpers/webkit/src/names.js helpers/webkit/src/frame.js
  resources/lists resources/ublock
].map { |path| "../../#{path}" }
project.files.each do |file|
  next unless file.path&.start_with?("../")

  if file.path == "../target/generated/ios/MellowCore.swift"
    file.path = "Core/MellowCore.swift"
  else
    abort "Unknown external file #{file.path}." unless external.include?(file.path) ||
      file.path.match?(%r{\A\.\./\.\./(?:crates/(?:address|blocking)/data|artwork)/[^/]+\z})
    path = file.real_path
    dest = output + "Resources" + path.basename
    abort "Duplicate resource." if dest.exist?
    # The filter lists are whole folders with their licences.
    FileUtils.cp_r(path, dest)
    # It makes the library in that folder. No package has it.
    FileUtils.rm_f(dest + "build.mjs") if dest.directory?
    file.path = "../Resources/#{path.basename}"
  end
end

target.build_configurations.each do |config|
  settings = config.build_settings
  settings["LIBRARY_SEARCH_PATHS"] = ["$(inherited)", '"$(SRCROOT)/Core/$(PLATFORM_NAME)"']
  settings["SWIFT_INCLUDE_PATHS"] = ["$(inherited)", '"$(SRCROOT)/Core"']
  settings["ENABLE_USER_SCRIPT_SANDBOXING"] = "YES"
end
project.save(output + name)
FileUtils.cp_r(source + name + "xcshareddata", output + name)

copy = Xcodeproj::Project.open(output + name)
abort "Unexpected script in Xcode project." unless copy.targets.all? { |t| t.shell_script_build_phases.empty? }
copy.files.each do |file|
  next if %w[SDKROOT BUILT_PRODUCTS_DIR].include?(file.source_tree)
  path = file.real_path
  abort "Missing or external file #{file.path}." unless path.exist? && path.realpath.to_s.start_with?(output.realpath.to_s + "/")
end
# The test scheme must never replace a browser installation or include
# the device checks in a regular build of the exported Xcode project.
app = copy.targets.find { |t| t.uuid == target.uuid }
runner = copy.targets.find { |t| t.uuid == tests.uuid }
abort "Missing simulator test host." unless runner.dependencies.map(&:target) == [app]
runner.build_configurations.each do |config|
  settings = config.build_settings
  abort "Unexpected simulator test settings." unless settings["TEST_TARGET_NAME"] == app.name &&
    settings["SUPPORTED_PLATFORMS"] == "iphonesimulator"
end
suite = runner.source_build_phase.files_references.map(&:real_path)
abort "Missing simulator tests." unless suite.sort == (output + "SimulatorTests").glob("*.swift").sort &&
  suite.include?(output + "SimulatorTests/SiteChecks.swift")
abort "Simulator tests included in app." unless (app.source_build_phase.files_references.map(&:real_path) & suite).empty?
icons = app.resources_build_phase.files_references.select { |f| f.path.end_with?("/site-icon.js") }
abort "Missing site icon script." unless icons.one? && FileUtils.compare_file(icons.first.real_path, "crates/session/src/site-icon.js")
checks = app.build_configurations.find { |c| c.name == "SiteCheck" }
abort "Missing WebKit test configuration." unless checks
app.build_configurations.each do |config|
  settings = config.build_settings
  separate = settings.fetch("PRODUCT_BUNDLE_IDENTIFIER").end_with?(".checks")
  enabled = settings["SWIFT_ACTIVE_COMPILATION_CONDITIONS"].to_s.split.include?("MELLOW_SITE_CHECK")
  expected = config.equal?(checks)
  abort "Unexpected site data settings for #{config.name}." unless separate == expected && enabled == expected
end
{"MellowNext" => "Debug", "MellowSiteChecks" => "SiteCheck"}.each do |scheme, config|
  path = output + name + "xcshareddata/xcschemes/#{scheme}.xcscheme"
  shared = Xcodeproj::XCScheme.new(path)
  launch = shared.launch_action
  abort "Unexpected launch configuration for #{scheme}." unless launch.build_configuration == config
  action = shared.test_action
  enabled = action.testables.reject(&:skipped?).flat_map { |t| t.buildable_references.map(&:target_uuid) }
  expected = config == "SiteCheck" ? [runner.uuid] : []
  abort "Unexpected test action for #{scheme}." unless action.build_configuration == config && enabled == expected
end
