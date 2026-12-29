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
target = project.targets.fetch(0)
abort "Expected one Mellow Next app." unless project.targets.length == 1 && target.name == "MellowNext"
phases = target.shell_script_build_phases
abort "Unexpected script phase." unless phases.map(&:name) == ["Build shared Rust session"]
phases.first.remove_from_project

FileUtils.cp_r(source + "MellowNext", output)
FileUtils.mkdir_p(output + "Resources")
project.files.each do |file|
  next unless file.path&.start_with?("../")

  if file.path == "../target/generated/ios/MellowCore.swift"
    file.path = "Core/MellowCore.swift"
  else
    abort "Unknown external file." unless file.path == "../../crates/session/src/site-icon.js" || file.path.match?(%r{\A\.\./\.\./(?:crates/(?:address|blocking)/data|artwork)/[^/]+\z})
    path = file.real_path
    dest = output + "Resources" + path.basename
    abort "Duplicate resource." if dest.exist?
    FileUtils.cp(path, dest)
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
abort "Unexpected script in Xcode project." unless copy.targets.first.shell_script_build_phases.empty?
copy.files.each do |file|
  next if %w[SDKROOT BUILT_PRODUCTS_DIR].include?(file.source_tree)
  path = file.real_path
  abort "Missing or external file #{file.path}." unless path.exist? && path.realpath.to_s.start_with?(output.realpath.to_s + "/")
end
# The test scheme must never replace a browser installation or include
# the device checks in a regular build of the exported Xcode project.
app = copy.targets.first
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
  launch = Xcodeproj::XCScheme.new(path).launch_action
  abort "Unexpected launch configuration for #{scheme}." unless launch.build_configuration == config
end
