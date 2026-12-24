# frozen_string_literal: true

LATE_VIEW = view
LATE_THREAD = Thread.new {
  LATE_ASKS.pop
  view
}
LATE_NESTED = {
  require_relative: require_relative("nested/by_require_relative"),
  load: load(File.join(__dir__, "nested/by_load.rb")),
  kernel_require: Kernel.require(File.join(__dir__, "nested/by_kernel_require")),
  view: NESTED_VIEWS
}

def view_of_a_loaded_method = view
