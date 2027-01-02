# caravan: what `caravan lib install`, `caravan lib look` and `caravan add` take as a target: a module
# (Foo, Foo@1.2, 'Foo>=1,<2'), a path written as one (./x, ../x, /x, ~/x), dist:AUTHOR/FILE,
# git+URL[#REF], an http(s) URL, or Foo@ one of those sources. Nothing else is guessed, and
# what's on disk never changes what an argument means.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $dir = $app->dir;
local $ENV{CARAVAN_TEST_SITE_DIR} = $dir->child('site')->stringify;

# a dist directory, and an archive of it
my $build = $dir->child('build/Caravan-Test-Tg-1');
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Tg", VERSION => "1");\n});
$build->child('lib/Caravan/Test/Tg.pm')->spew(qq{package Caravan::Test::Tg;\nour \$VERSION = "1";\n1;\n});
$build->child('META.json')->spew(qq({"name":"Caravan-Test-Tg","version":"1","meta-spec":{"version":2},"provides":{"Caravan::Test::Tg":{"file":"lib/Caravan/Test/Tg.pm","version":"1"}}}\n));
$dir->child('vendor')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('vendor/Caravan-Test-Tg-1.tar.gz'), "Caravan-Test-Tg-1") == 0 or die;

sub usage_error {
    my ($args, $re, $name) = @_;
    $app->run(@$args);
    is $app->exit_code, 2, "$name: a usage error" or diag $app->stderr;
    like $app->stderr, $re, "$name: says how to write it" or diag $app->stderr;
}

# ---- paths, written as paths -------------------------------------------------------------
{
    local $ENV{SHELL} = "/usr/bin/true";
    for my $cmd (["lib", "install", "-n"], ["lib", "look"]) {
        for my $t ("./build/Caravan-Test-Tg-1", "./vendor/Caravan-Test-Tg-1.tar.gz", "$dir/vendor/Caravan-Test-Tg-1.tar.gz", "Caravan::Test::Tg\@./build/Caravan-Test-Tg-1") {
            $app->run(@$cmd, $t);
            is $app->exit_code, 0, "@$cmd $t" or diag $app->stderr;
        }
    }
    $app->run_in_dir('build', "lib", "install", "-n", "../vendor/Caravan-Test-Tg-1.tar.gz");
    is $app->exit_code, 0, "../PATH" or diag $app->stderr;
    # . and .. are paths
    for my $t ([qw(build/Caravan-Test-Tg-1 lib install -n .)], [qw(build/Caravan-Test-Tg-1 lib look .)], [qw(build/Caravan-Test-Tg-1/lib lib install -n ..)], ['build/Caravan-Test-Tg-1', qw(lib install -n), "Caravan::Test::Tg\@."]) {
        $app->run_in_dir(@$t);
        is $app->exit_code, 0, "@$t" or diag $app->stderr;
    }
}
{
    local $ENV{HOME} = "";
    $app->run("lib", "install", "-n", "~/x");
    is $app->exit_code, 2, "~/ with no home known";
    like $app->stderr, qr{~/x: no home directory is known for ~}, "... says so" or diag $app->stderr;
}
$app->run("lib", "install", "-n", "./nope");
isnt $app->exit_code, 0, "a missing path";
like $app->stderr, qr{\./nope: no such file or directory};

# a path, not a URI: %20 is literal
$dir->child('a b')->mkpath;
$dir->child('vendor/Caravan-Test-Tg-1.tar.gz')->copy($dir->child('a b/Caravan-Test-Tg-1.tar.gz'));
$app->run("lib", "install", "-n", "./a b/Caravan-Test-Tg-1.tar.gz");
is $app->exit_code, 0, "a path with a space" or diag $app->stderr;
$app->run("lib", "install", "-n", "./a%20b/Caravan-Test-Tg-1.tar.gz");
isnt $app->exit_code, 0, "%20 in a path is literal";
like $app->stderr, qr{a%20b/Caravan-Test-Tg-1\.tar\.gz: no such file or directory};

# ---- the cpanm traps: what's on disk doesn't change what an argument is ------------------
# `lib` with a lib/ directory here is the pragma, from the index; ./lib is the directory
$dir->child('lib')->mkpath;
$app->run("lib", "install", "-n", "lib");
is $app->exit_code, 0, "lib install lib, with lib/ here" or diag $app->stderr;
like $app->stdout . $app->stderr, qr{^lib is up to date|\blib-[\d.]+}m, "... is the lib pragma" or diag $app->stderr;
{
    local $ENV{SHELL} = "/bin/pwd";
    $app->run("lib", "look", "lib");
    is $app->exit_code, 0, "lib look lib, with lib/ here" or diag $app->stderr;
    like $app->stdout . $app->stderr, qr{/lib-[\d.]+}, "... opens the pragma's release";
}
$app->run("lib", "install", "-n", "./lib");
isnt $app->exit_code, 0, "./lib is the directory, with no dist in it";
unlike $app->stderr, qr/isn't a module name|usage/i, "... read as a path";

# AUTHOR/Dist-1.0.tar.gz: the same error, whether or not a file is at that path
for my $exists (0, 1) {
    if ($exists) {
        $dir->child('ETHER')->mkpath;
        $dir->child('vendor/Caravan-Test-Tg-1.tar.gz')->copy($dir->child('ETHER/Caravan-Test-Tg-1.tar.gz'));
    }
    my $there = $exists ? "with the file there" : "with no file there";
    for my $cmd (["lib", "install"], ["lib", "look"]) {
        usage_error([@$cmd, "ETHER/Caravan-Test-Tg-1.tar.gz"], qr{ETHER/Caravan-Test-Tg-1\.tar\.gz isn't a module name\. For a local path: \./ETHER/Caravan-Test-Tg-1\.tar\.gz; for a PAUSE release: dist:ETHER/Caravan-Test-Tg-1\.tar\.gz}, "@$cmd AUTHOR/FILE $there");
    }
}
usage_error(["lib", "install", "vendor/Caravan-Test-Tg-1.tar.gz"], qr{For a local path: \./vendor/Caravan-Test-Tg-1\.tar\.gz$}m, "a relative path that exists, not written as one");

# ---- other spellings: refused, with the one to use ----------------------------------------
usage_error(["lib", "install", "file:vendor/Caravan-Test-Tg-1.tar.gz"], qr{written as a path: \./vendor/Caravan-Test-Tg-1\.tar\.gz}, "file:");
usage_error(["lib", "install", "dir:build/Caravan-Test-Tg-1"], qr{written as a path: \./build/Caravan-Test-Tg-1}, "dir:");
usage_error(["lib", "install", "file://$dir/vendor/Caravan-Test-Tg-1.tar.gz"], qr{written as a path: \Q$dir\E/vendor/Caravan-Test-Tg-1\.tar\.gz}, "a file:// URL");
usage_error(["lib", "install", "dist+ETHER/Try-Tiny-0.31.tar.gz"], qr{write it as dist:ETHER/Try-Tiny-0\.31\.tar\.gz}, "dist+");
usage_error(["lib", "install", "url+https://example.org/Foo-1.tar.gz"], qr{write the URL on its own: https://example\.org/Foo-1\.tar\.gz}, "url+");
usage_error(["lib", "install", "dsit:ETHER/Foo-1.tar.gz"], qr{Did you mean dist:\?}, "a misspelt kind");
usage_error(["lib", "install", "foo:bar"], qr{unknown source kind foo:}, "an unknown kind");
usage_error(["lib", "install", "git://example.org/Foo.git"], qr{git\+git://example\.org/Foo\.git}, "a bare git://");
usage_error(["lib", "install", "ssh://git\@example.org/Foo.git"], qr{git\+ssh://}, "a bare ssh://");
usage_error(["lib", "install", "git\@github.com:me/Foo.git"], qr{git\+git\@github\.com:me/Foo\.git}, "git's user\@host:path");
usage_error(["lib", "install", "git+https://example.org/Foo.git#"], qr{no ref after #}, "an empty ref");
usage_error(["lib", "install", "https://example.org/Foo.git"], qr{a repository needs git\+ before it: git\+https://example\.org/Foo\.git$}m, "an https repository");
usage_error(["lib", "install", "https://example.org/Foo.git\@v1"], qr{a repository needs git\+ before it: git\+https://example\.org/Foo\.git#v1$}m, "an https repository\@REF");
usage_error(["lib", "install", "git+https://example.org/Foo.git\@v1"], qr{write the ref after #: git\+https://example\.org/Foo\.git#v1$}m, "git+URL\@REF");
usage_error(["lib", "install", "Foo\@https://example.org/Foo.git\@v1"], qr{Foo\@git\+https://example\.org/Foo\.git#v1$}m, "Foo\@URL.git\@REF");
# a module as perl names its file (Can't locate Foo/Bar.pm in @INC)
# whether or not that file is here: the parser never looks
$app->run("lib", "install", "-n", "-v", "Try::Tiny");
my $as_module = $app->stdout . $app->stderr;
like $as_module, qr{Try-Tiny-}, "lib install -n -v Try::Tiny" or diag $as_module;
for my $here (0, 1) {
    if ($here) {
        $dir->child('Caravan/Test')->mkpath;
        $dir->child('Caravan/Test/Tg.pm')->spew("die;\n");
        $dir->child('Try')->mkpath;
        $dir->child('Try/Tiny.pm')->spew("die;\n");
    }
    my $where = $here ? "with the file here" : "with no such file";
    $app->run("lib", "install", "-n", "Caravan/Test/Tg.pm\@./build/Caravan-Test-Tg-1");
    is $app->exit_code, 0, "lib install -n Foo/Bar.pm\@SOURCE, $where" or diag $app->stderr;
    unlike $app->stderr, qr/doesn't seem to provide/, "... is Caravan::Test::Tg" or diag $app->stderr;
    $app->run("lib", "install", "-n", "-v", "Try/Tiny.pm");
    is $app->exit_code, 0, "lib install -n Foo/Bar.pm, $where" or diag $app->stderr;
    is $app->stdout . $app->stderr, $as_module, "... is Try::Tiny from the index";
}
$dir->child($_)->remove_tree for qw(Caravan Try);
usage_error(["lib", "install", "lib/Caravan/Test/Tg.pm"], qr{lib/Caravan/Test/Tg\.pm: write it as a module: Caravan::Test::Tg$}m, "a module's file under lib/");
usage_error(["lib", "install", "dist:"], qr{dist: needs a PAUSE path}, "an empty dist:");
usage_error(["lib", "install", "Foo~1.0"], qr{'Foo>=1\.0'}, "cpanm's ~RANGE");
usage_error(["lib", "install", "Foo\@stable"], qr{Foo\@stable: stable isn't a version or a source}, "Foo\@WORD");
usage_error(["lib", "install", "Caravan::Test::Tg=./build/Caravan-Test-Tg-1"], qr{for a source, write Caravan::Test::Tg\@\./build/Caravan-Test-Tg-1}, "Foo=SOURCE");
usage_error(["lib", "install", "Try::Tiny=0.31"], qr{for a version, write Try::Tiny\@0\.31 or 'Try::Tiny==0\.31'}, "Foo=VERSION");
usage_error(["lib", "install", "--ref", "v1", "Foo"], qr{unexpected argument '--ref'}, "no --ref");

# Foo@SOURCE in caravan lib, without Foo in it: a warning, and the install carries on
$app->run("lib", "install", "Try::Tiny\@./build/Caravan-Test-Tg-1");
is $app->exit_code, 0, "lib install Foo\@SOURCE, without Foo in it" or diag $app->stderr;
like $app->stderr, qr{^warning: \S*build/Caravan-Test-Tg-1 doesn't seem to provide Try::Tiny \(it provides Caravan::Test::Tg\)$}m, "... warns, saying what it has" or diag $app->stderr;

# ---- caravan add ----------------------------------------------------------------------------
$app->write_cpanfile("# deps\n");
$app->run_ok("add", "Caravan::Test::Tg\@./vendor/Caravan-Test-Tg-1.tar.gz");
is $dir->child('cpanfile')->slurp, "# deps\nrequires 'Caravan::Test::Tg', url => 'file:vendor/Caravan-Test-Tg-1.tar.gz';\n", "MODULE\@./ARCHIVE";
$app->run_ok("add", "Caravan::Test::Tg\@./build/Caravan-Test-Tg-1");
like $dir->child('cpanfile')->slurp, qr{^requires 'Caravan::Test::Tg', url => 'file:build/Caravan-Test-Tg-1';$}m, "MODULE\@./DIR";
$app->run_ok("exec", "perl", "-MCaravan::Test::Tg", "-e", 'print $Caravan::Test::Tg::VERSION');
is $app->stdout, "1";

my $before = $dir->child('cpanfile')->slurp;
sub add_error {
    my ($arg, $re, $name) = @_;
    $app->run("add", $arg);
    isnt $app->exit_code, 0, "add $name: an error";
    like $app->stderr, $re, "add $name: says how to write it" or diag $app->stderr;
    is $dir->child('cpanfile')->slurp, $before, "add $name: the cpanfile is untouched";
}
add_error("./build/Caravan-Test-Tg-1", qr{caravan add needs the module name for \S*build/Caravan-Test-Tg-1\nhelp: caravan add Caravan::Test::Tg\@\S*build/Caravan-Test-Tg-1}, "a source with no name (its META's module suggested)");
add_error("dist:ETHER/Try-Tiny-0.31.tar.gz", qr{help: caravan add Its::Module\@dist:ETHER/Try-Tiny-0\.31\.tar\.gz}, "a dist with no name");
add_error("Try::Tiny=3", qr{Try::Tiny=3: for a version, write Try::Tiny\@3 or 'Try::Tiny==3'}, "MODULE=VERSION");
add_error("Try::Tiny=0.31", qr{for a version, write Try::Tiny\@0\.31 or 'Try::Tiny==0\.31'}, "MODULE=X.Y");
add_error("Try::Tiny=>3", qr{Try::Tiny=>3: did you mean 'Try::Tiny>=3'\?}, "MODULE=>VERSION");
add_error("Try::Tiny=<3", qr{did you mean 'Try::Tiny<=3'\?}, "MODULE=<VERSION");
add_error("Caravan::Test::Tg=./build/Caravan-Test-Tg-1", qr{for a source, write Caravan::Test::Tg\@\./build/Caravan-Test-Tg-1}, "MODULE=SOURCE");
add_error("Caravan::Test::Tg\@vendor/Caravan-Test-Tg-1.tar.gz", qr{For a local path: Caravan::Test::Tg\@\./vendor/Caravan-Test-Tg-1\.tar\.gz}, "MODULE\@relative path");
add_error("Caravan::Test::Tg\@ETHER/Caravan-Test-Tg-1.tar.gz", qr{Caravan::Test::Tg\@\./ETHER/Caravan-Test-Tg-1\.tar\.gz; for a PAUSE release: Caravan::Test::Tg\@dist:ETHER/Caravan-Test-Tg-1\.tar\.gz}, "MODULE\@AUTHOR/FILE, with the file there");
add_error("https://example.org/Foo.git\@v1", qr{help: caravan add Its::Module\@git\+https://example\.org/Foo\.git#v1$}m, "URL.git\@REF");
add_error("Foo=https://example.org/Foo.git\@v1", qr{for a source, write Foo\@git\+https://example\.org/Foo\.git#v1$}m, "MODULE=URL.git\@REF");
add_error("lib/Caravan/Test/Tg.pm", qr{write it as a module: Caravan::Test::Tg$}m, "a module's file");
add_error("Caravan::Test::Tg\@lib", qr{lib isn't a version or a source}, "MODULE\@lib, with lib/ here");
# the source is built with a warning; the project's install then hasn't got the module
add_error("Try::Tiny\@./build/Caravan-Test-Tg-1", qr{^warning: \S*build/Caravan-Test-Tg-1 doesn't seem to provide Try::Tiny \(it provides Caravan::Test::Tg\)\n(?s:.*)^error: Try::Tiny \(from \S+\) didn't install$}m, "a source that doesn't provide the module");
$app->run_in_dir('build/Caravan-Test-Tg-1', "add", "Caravan/Test/Tg.pm\@.");
is $app->exit_code, 0, "add Foo/Bar.pm\@." or diag $app->stderr;
like $dir->child('cpanfile')->slurp, qr{^requires 'Caravan::Test::Tg', url => 'file:build/Caravan-Test-Tg-1';$}m, "... writes the module's name";
unlike $dir->child('cpanfile')->slurp, qr{Tg\.pm}, "... never its file";
$app->run_in_dir('build/Caravan-Test-Tg-1', "add", "Caravan::Test::Tg\@.");
is $app->exit_code, 0, "add MODULE\@." or diag $app->stderr;
like $dir->child('cpanfile')->slurp, qr{^requires 'Caravan::Test::Tg', url => 'file:build/Caravan-Test-Tg-1';$}m, "... the directory, relative to the cpanfile";
$before = $dir->child('cpanfile')->slurp;
$app->run("add", "--ref", "v1", "Foo");
isnt $app->exit_code, 0, "no --ref";
$app->run_ok("add", "--help");
unlike $app->stdout, qr/--ref\b/, "and add's help doesn't list it";

# an exact version, side by side with a source
$app->run_ok("add", "Try::Tiny==0.31");
like $dir->child('cpanfile')->slurp, qr{^requires 'Try::Tiny', '== 0\.31';$}m, "MODULE==VERSION is an exact version";
$app->run_ok("add", "Try::Tiny\@0.30");
like $dir->child('cpanfile')->slurp, qr{^requires 'Try::Tiny', '== 0\.30';$}m, "MODULE\@VERSION too";

# whether or not a Try/Tiny.pm is here: the module
$dir->child('Try')->mkpath;
$dir->child('Try/Tiny.pm')->spew("die;\n");
$app->run_ok("add", "Try/Tiny.pm");
like $dir->child('cpanfile')->slurp, qr{^requires 'Try::Tiny';$}m, "add Foo/Bar.pm writes Foo::Bar, with Foo/Bar.pm here";
$dir->child('Try')->remove_tree;

# `lib` with lib/ here: the pragma
$app->run_ok("add", "lib");
like $dir->child('cpanfile')->slurp, qr{^requires 'lib';$}m, "add lib, with lib/ here, is the pragma";

# a cpanfile pin that doesn't provide its module: a warning, then the install's error
$dir->child('build2/Caravan-Test-Tg2-1/lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->copy($dir->child('build2/Caravan-Test-Tg2-1/Makefile.PL'));
$build->child('lib/Caravan/Test/Tg.pm')->copy($dir->child('build2/Caravan-Test-Tg2-1/lib/Caravan/Test/Tg.pm'));
$app->write_cpanfile("requires 'Try::Tiny', url => 'file:build2/Caravan-Test-Tg2-1';\n");
$app->run("install");
isnt $app->exit_code, 0, "a pin of a dist without the module";
like $app->stderr, qr{^warning: \S*build2/Caravan-Test-Tg2-1 doesn't seem to provide Try::Tiny \(it provides Caravan::Test::Tg\)$}m, "... warns, saying what it has" or diag $app->stderr;

done_testing;
