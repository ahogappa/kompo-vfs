# frozen_string_literal: true

# Writes the symbols kompo's fs.c defines, for the files below a directory.
image, wd, output = ARGV
files = Dir.glob("**/*", base: image).sort.select { |name| File.file?(File.join(image, name)) }
contents = files.map { |name| File.binread(File.join(image, name)) }
offsets = contents.each_with_object([0]) { |content, sums| sums << sums.last + content.bytesize }
paths = files.map { |name| "#{wd}/#{name}\0" }.join

File.write(output, <<~C)
  const int COMPRESSION_ENABLED = 0;
  const char FILES[] = {#{(contents.join.bytes + [0]).join(",")}};
  const int FILES_SIZE = #{offsets.last};
  const unsigned long long FILES_SIZES[] = {#{offsets.join(",")}};
  const char COMPRESSED_FILES[] = {0};
  const int COMPRESSED_FILES_SIZE = 0;
  const unsigned long long COMPRESSED_SIZES[] = {0};
  char FILES_BUFFER[1];
  const int FILES_BUFFER_SIZE = 0;
  const unsigned long long ORIGINAL_SIZES[] = {0};
  const char PATHS[] = {#{paths.bytes.join(",")}};
  const int PATHS_SIZE = #{paths.bytesize};
  const char WD[] = "#{wd}";
C
