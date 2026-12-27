# bead: with plenv's shim as `perl` on PATH, bead run and bead exec run the perl the shim
# would pick, without the shim (a shell script that runs `plenv exec`, ~40ms a run): that
# perl's bin directory goes in the command's PATH ahead of the shim, and PLENV_VERSION is its
# version, as `plenv exec` sets them. The pick follows plenv's scripts (plenv-version-name,
# plenv-version-file, plenv-which); when plenv's choice doesn't resolve, bead isn't sure of
# it, or BEAD_DISABLE=plenv-shim, the shim runs as before.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Path::Tiny ();
use Cwd ();

my $bead = Bead::Test::bead_bin();
delete @ENV{qw(BEAD_PERL BEAD_DISABLE PLENV_VERSION PLENV_DIR PLENV_HOOK_PATH CDPATH)};

my $scratch = Bead::Test::scratch_perl() or plan skip_all => "needs a scratch perl (tests/.scratch-perl)";
$scratch = Cwd::abs_path($scratch);

# a plenv root: versions "a" and "b", wrappers that say which ran ("a" global), a shim in
# `plenv rehash`'s format that says it ran, and "perl-c" without a perl next to a "c" with one
my $root = Path::Tiny->tempdir;
my $wrapper = sub {
    my ($file, $mark) = @_;
    $file->parent->mkpath;
    $file->spew("#!/bin/sh\nBEAD_TEST_PLENV=$mark; export BEAD_TEST_PLENV\nexec '$scratch' \"\$@\"\n");
    chmod 0755, $file;
};
$wrapper->($root->child("versions/$_/bin/perl"), $_) for qw(a b c);
$wrapper->($root->child("versions/a/bin/prove"), "a-prove");
# a command of plenv's perl's that the shell's PATH has ahead of the shims, too
my $pre = Path::Tiny->tempdir;
for ([$root->child("versions/a/bin/hello"), "plenv"], [$pre->child("hello"), "shell"]) {
    $_->[0]->spew("#!/bin/sh\necho '$_->[1] hello'\n");
    chmod 0755, $_->[0];
}
$root->child("versions/perl-c/bin")->mkpath;
$root->child("version")->spew("a\n");
my $shim = <<"SH";
#!/usr/bin/env bash
set -e
program="\${0##*/}"
export PLENV_ROOT="$root"
BEAD_TEST_PLENV=shim; export BEAD_TEST_PLENV
exec '$scratch' "\$@"
SH
my $put_shim = sub { $root->child("shims")->mkpath; $root->child("shims/perl")->spew(@_); chmod 0755, $root->child("shims/perl") };
$put_shim->($shim);

# the project: a dist with a `prove` of its own, so the artifacts have a bin directory
my $app = cli(clean => 1);
my $dist = $app->dir->child("build/Bead-Test-Prove-1");
$dist->child("lib/Bead/Test")->mkpath;
$dist->child("script")->mkpath;
$dist->child("lib/Bead/Test/Prove.pm")->spew("package Bead::Test::Prove;\nour \$VERSION = '1';\n1;\n");
$dist->child("script/prove")->spew("#!perl\nprint \"project prove\\n\";\n");
$dist->child("Makefile.PL")->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Prove", VERSION_FROM => "lib/Bead/Test/Prove.pm", EXE_FILES => ["script/prove"]);\n});
$dist->child("META.json")->spew(qq({"name":"Bead-Test-Prove","version":"1","meta-spec":{"version":2},"provides":{"Bead::Test::Prove":{"file":"lib/Bead/Test/Prove.pm","version":"1"}}}\n));
system("tar", "-C", $app->dir->child("build"), "-czf", $app->dir->child("Bead-Test-Prove-1.tar.gz"), "Bead-Test-Prove-1") == 0 or die;
$app->write_cpanfile("requires 'Bead::Test::Prove', url => 'file:Bead-Test-Prove-1.tar.gz';\n");
my $show = 'print "$ENV{BEAD_TEST_PLENV} ", $ENV{PLENV_VERSION} // "-", " $ENV{PATH}\n";';
$app->write_file("show.pl", $show);
$app->dir->child("sub")->mkpath;
$app->write_file("sub/show.pl", $show);

my %plenv = (PLENV_ROOT => "$root", PATH => "$pre:$root/shims:$ENV{PATH}");
my $with = sub {
    my ($env, @cmd) = @_;
    local @ENV{keys %plenv} = values %plenv;
    local @ENV{keys %$env} = values %$env;
    $app->cmd(@cmd);
    is $app->exit_code, 0, "@cmd" or diag $app->stderr;
};
# which perl ran, the PLENV_VERSION it saw, and the first plenv directory in its PATH:
# "a a a" (versions/a's), "shim - shims" (the shim, PATH and PLENV_VERSION as the shell's)
my $ran = sub {
    my ($mark, $version, $path) = split / /, (split /\n/, $app->stdout)[0] // "", 3;
    my @path = split /:/, $path // "";
    my ($bin) = grep m{^\Q$root\E/(versions/|shims$)}, @path;
    my $where = !defined $bin ? "none" : $bin =~ m{/shims$} ? "shims" : $bin =~ m{/versions/([^/]+)/bin$} ? $1 : $bin;
    return "$mark $version $where";
};

$with->({}, $bead, "install");

for my $cmd (["exec", "perl", "-e", $show], ["exec", "--", "perl", "show.pl"], ["run", "-e", $show], ["run", "show.pl"], ["run", "sub/show.pl"]) {
    $with->({}, $bead, @$cmd);
    is $ran->(), "a a a", "bead @$cmd runs plenv's perl, without the shim";
}
$app->write_file("own.pl", $show);
$with->({}, $bead, "run", "--script", "own.pl");
is $ran->(), "a a a", "and so does a script's own environment";

# the artifacts' bin directory stays ahead of plenv's
$with->({}, $bead, "exec", "--", "sh", "-c", 'echo "$PATH"');
my @path = split /:/, $app->stdout =~ s/\n\z//r;
my ($art) = grep { $path[$_] !~ m{^\Q$root\E/} && -x "$path[$_]/prove" && $path[$_] =~ /\Q@{[$app->dir->basename]}\E|bead-home/ } 0..$#path;
my ($ver) = grep { $path[$_] eq "$root/versions/a/bin" } 0..$#path;
my ($shims) = grep { $path[$_] eq "$root/shims" } 0..$#path;
my ($shell) = grep { $path[$_] eq "$pre" } 0..$#path;
ok defined $art && defined $ver && defined $shims && defined $shell && $art < $shell && $shell < $ver && $ver == $shims - 1, "PATH: the project's bin, the shell's PATH up to the shims, plenv's perl's, then the shims" or diag $app->stdout;
$with->({}, $bead, "exec", "hello");
is $app->stdout, "shell hello\n", "a command ahead of the shims in the shell's PATH still wins";
$with->({}, $bead, "exec", "prove");
is $app->stdout, "project prove\n", "the project's prove, not plenv's";

# a perl the command starts itself, and its failure isn't hidden
$with->({}, $bead, "exec", "--", "sh", "-c", "perl -e '$show' && echo done");
is $ran->(), "a a a", "a perl started by the command runs plenv's too";
like $app->stdout, qr/\ndone\n\z/, "and it succeeded";
$with->({}, $bead, "exec", "--", "sh", "-c", 'cd sub && perl show.pl');
is $ran->(), "a a a", "after a cd: the version picked where bead started, as plenv exec's PATH does";

# plenv's rules pick the version
$with->({ PLENV_VERSION => "b" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "b b b", "PLENV_VERSION";
$with->({ PLENV_VERSION => "perl-b" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim perl-b shims", "PLENV_VERSION with an extraneous perl- prefix: the shim, which warns about it";
$app->write_file(".plenv-version", "b\n");
$with->({}, $bead, "run", "show.pl");
is $ran->(), "b b b", ".plenv-version";
$app->dir->child(".plenv-version")->remove;
$app->write_file(".perl-version", "b\n");
$with->({}, $bead, "run", "show.pl");
is $ran->(), "b b b", ".perl-version";
$app->dir->child(".perl-version")->remove;

# PLENV_DIR, made absolute from the current directory as plenv's `cd` does
my $other = Path::Tiny->tempdir;
$other->child("deep/er")->mkpath;
$other->child(".plenv-version")->spew("b\n");
$app->write_file(".plenv-version", "c\n");
$with->({ PLENV_DIR => "$other/deep/er" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "b b b", "PLENV_DIR: its own version file, up from it";
# ../o from w/base/here: w/base/o, w/base, then w, which has the version, before the
# current directory's own
$app->dir->child("w/base/here")->mkpath;
$app->dir->child("w/base/o")->mkpath;
$app->write_file("w/.plenv-version", "b\n");
$app->write_file("w/base/here/.plenv-version", "c\n");
$with->({ PLENV_DIR => "../o" }, "sh", "-c", qq{cd w/base/here && exec '$bead' exec perl ../../../show.pl});
is $ran->(), "b b b", "a relative PLENV_DIR, from where it is up";
$app->dir->child("w")->remove_tree;
$app->dir->child(".plenv-version")->remove;
$with->({ PLENV_DIR => "/nonexistent/dir" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim - shims", "a PLENV_DIR that isn't there: the shim (plenv fails there)";

# the shell's $PWD, a link: plenv looks up from it, not from where it points
my $base = Path::Tiny->tempdir;
$base->child("via")->mkpath;
$base->child("via/.plenv-version")->spew("b\n");
symlink Cwd::abs_path($app->dir), $base->child("via/proj") or die $!;
$with->({}, "sh", "-c", qq{cd '$base/via/proj' && exec '$bead' exec perl show.pl});
is $ran->(), "b b b", "the version file up from \$PWD";

# what plenv wouldn't run as bead would: the shim
$with->({ PLENV_VERSION => "nope" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim nope shims", "a version plenv lacks";
$with->({ PLENV_VERSION => "perl-c" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim perl-c shims", "versions/perl-c is there without a perl: plenv takes it, not c";
$with->({ PLENV_VERSION => $root->child("versions/a")->stringify }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim $root/versions/a shims", "a version that's a path";
$with->({ PLENV_VERSION => "system" }, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim system shims", "system";
$root->child("plenv.d/exec")->mkpath;
$root->child("plenv.d/exec/hook.bash")->spew("true\n");
$with->({}, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim - shims", "plenv has an exec hook";
$root->child("plenv.d")->remove_tree;
$put_shim->($shim =~ s/^export PLENV_ROOT=.*\n//mr);
$with->({}, $bead, "exec", "perl", "show.pl");
is $ran->(), "shim - shims", "a shim that doesn't name its root";
$put_shim->($shim);

# the opt-out
for my $off ("plenv-shim", "all") {
    $with->({ BEAD_DISABLE => $off }, $bead, "exec", "perl", "show.pl");
    is $ran->(), "shim - shims", "BEAD_DISABLE=$off runs the shim";
}
$app->write_file("bead.toml", "[install]\ndisable = [\"plenv-shim\"]\n");
$with->({}, $bead, "run", "show.pl");
is $ran->(), "shim - shims", "bead.toml's install.disable runs the shim";
$app->dir->child("bead.toml")->remove;

# carmel exec runs the shim, as Carmel does
my $carmel = cli(clean => 1);
$carmel->write_cpanfile("");
{
    local @ENV{keys %plenv} = values %plenv;
    $carmel->run_ok("carmel", "install");
    $carmel->write_file("show.pl", $show);
    $carmel->run_ok("carmel", "exec", "perl", "show.pl");
    like $carmel->stdout, qr/^shim /, "carmel exec runs the shim";
}

done_testing;
