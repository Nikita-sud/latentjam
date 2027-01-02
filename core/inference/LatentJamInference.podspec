# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
Pod::Spec.new do |s|
  s.name = 'LatentJamInference'
  s.version = '1.0.0'
  s.summary = 'Static on-device inference and vector search for LatentJam.'
  s.homepage = 'https://github.com/Nikita-sud/latentjam'
  s.license = { :type => 'Apache-2.0' }
  s.author = 'LatentJam Project'
  s.source = { :git => 'https://github.com/Nikita-sud/latentjam.git' }
  s.platform = :ios, '15.1'
  s.static_framework = true
  s.source_files = 'include/lj_infer.h', 'src/main/cpp/ljdots.{cc,h}'
  s.public_header_files = 'include/lj_infer.h', 'src/main/cpp/ljdots.h'
  s.preserve_paths = 'ios/build-rust.sh', 'rust/Cargo.*', 'rust/src/**/*', 'rust/lj-infer/**/*'
  s.libraries = 'c++'
  s.compiler_flags = '-O3 -ffp-contract=off'
  s.pod_target_xcconfig = {
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++17',
    'ENABLE_USER_SCRIPT_SANDBOXING' => 'NO',
  }
  # The Kotlin framework is linked separately by the host. Keep this archive out of the app resources.
  archive = '$(PODS_CONFIGURATION_BUILD_DIR)/LatentJamInference/liblj_infer_mobile.a'
  s.user_target_xcconfig = { 'OTHER_LDFLAGS' => %Q($(inherited) "#{archive}") }
  s.script_phase = {
    :name => 'Build LatentJam inference',
    :script => '/bin/sh "$PODS_TARGET_SRCROOT/ios/build-rust.sh"',
    :execution_position => :before_compile,
    :output_files => [archive],
    :always_out_of_date => '1',
  }
end
