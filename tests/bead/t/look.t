# bead: `bead look MODULE` opens $SHELL in the build directory of the project's pinned
# build, as `carmel look` does; `bead lib look MODULE` unpacks the release afresh in a work
# directory and opens $SHELL there, as `cpanm --look` does. A fake shell records where it
# was started and what was there.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my $tmp = Path::Tiny->tempdir;
my $shell = $tmp->child("shell");
$shell->spew(<<'SH');
#!/bin/sh
{ pwd; ls -a; } > "$LOOK_OUT"
SH
chmod 0755, $shell;
my $out = $tmp->child("out");
local $ENV{LOOK_OUT} = "$out";
local $ENV{SHELL} = "$shell";
my $looked = sub {
    return unless $out->exists;
    my($cwd, @files) = $out->lines({ chomp => 1 });
    $out->remove;
    return ($cwd, { map { $_ => 1 } @files });
};

# in a project: the pinned build
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->run_ok("install");
$app->run_ok("look", "Try::Tiny");
my($cwd, $files) = $looked->();
like $cwd, qr{/builds/.*/Try-Tiny-0\.30$}, "bead look: the pinned build's directory";
ok $files->{blib}, "the build, as built";
like $app->stderr, qr/^Entering \S+Try-Tiny-0\.30 with \Q$shell\E$/m, "and says where";

$app->run("look", "No::Such::Module");
isnt $app->exit_code, 0;
like $app->stderr, qr/can't find a module named 'No::Such::Module' in the cpanfile dependencies/, "a module the project doesn't have";
ok !$out->exists, "no shell";

# the pin isn't built here: a checkout on a new machine
my $fresh = cli(clean => 1);
$fresh->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->dir->child("cpanfile.snapshot")->copy($fresh->dir->child("cpanfile.snapshot"));
$fresh->run("look", "Try::Tiny");
isnt $fresh->exit_code, 0, "bead look before bead install";
like $fresh->stderr, qr/bead install/, "says to run bead install first";
ok !$out->exists, "no shell";

{
    local $ENV{SHELL} = "";
    $app->run("look", "Try::Tiny");
    isnt $app->exit_code, 0, "no SHELL";
    like $app->stderr, qr/SHELL isn't set/;
}

# outside a project: a fresh unpack in bead's work directory
my $lib = cli();
$lib->run_ok("lib", "look", "Try::Tiny\@0.29");
($cwd, $files) = $looked->();
like $cwd, qr{/work/[^/]+/.*/Try-Tiny-0\.29$}, "bead lib look: an unpack in the work directory";
ok $files->{"Makefile.PL"}, "the release's files";
ok !$files->{blib}, "not built";
ok -d $cwd, "left there after the shell exits";
like $lib->stderr, qr/^Entering \Q$cwd\E with \Q$shell\E$/m, "says where";

$lib->run_ok("lib", "look", "Try::Tiny>=0.20,<0.30");
($cwd) = $looked->();
like $cwd, qr{/Try-Tiny-0\.29$}, "a version range";

my $tarball = $tmp->child("Bead-Look-Test-1.tar.gz");
my $src = $tmp->child("src/Bead-Look-Test-1");
$src->child("lib/Bead/Look")->mkpath;
$src->child("Makefile.PL")->spew(qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "Bead::Look::Test", VERSION => "1");\n});
$src->child("lib/Bead/Look/Test.pm")->spew(qq{package Bead::Look::Test;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $tmp->child("src"), "-czf", $tarball, "Bead-Look-Test-1") == 0 or die "tar failed";
$lib->run_ok("lib", "look", "$tarball");
($cwd, $files) = $looked->();
like $cwd, qr{/Bead-Look-Test-1$}, "a tarball";
ok $files->{lib};

$lib->run_ok("lib", "look", "--dev", "CPAN::Test::Dummy::Perl5::Developer");
($cwd) = $looked->();
like $cwd, qr{/CPAN-Test-Dummy-Perl5-Developer-0\.01_01$}, "--dev: a developer release";

$lib->run("lib", "look", "No::Such::Module::For::Bead");
isnt $lib->exit_code, 0, "a module that isn't on CPAN";
ok !$out->exists;

{
    local $ENV{SHELL} = "";
    $lib->run("lib", "look", "Try::Tiny");
    isnt $lib->exit_code, 0, "no SHELL";
    like $lib->stderr, qr/SHELL isn't set/;
}

# a Ctrl-C at the shell's prompt is the shell's: bead, waiting for it, carries on. The
# shell gets SIGINT's default handling back (it traps it here).
my $intsh = $tmp->child("intsh");
$intsh->spew(<<'SH');
#!/bin/sh
trap 'echo trapped >> "$LOOK_OUT"' INT
kill -INT 0
sleep 1
echo after >> "$LOOK_OUT"
SH
chmod 0755, $intsh;
for my $case (["lib", $lib, "lib", "look", "Try::Tiny"], ["project", $app, "look", "Try::Tiny"]) {
    my($name, $cli, @args) = @$case;
    local $ENV{SHELL} = "$intsh";
    $cli->cmd("perl", "-e", 'setpgrp(0, 0); exec @ARGV', Bead::Test::bead_bin(), @args);
    is $cli->exit_code, 0, "$name: bead survives the Ctrl-C" or diag $cli->stderr;
    is $out->exists && $out->slurp, "trapped\nafter\n", "$name: the shell had it";
    $out->remove;
}

# a look takes no build lock: from its shell, a `bead lib install` of the same release
# (not built yet: a BEAD_HOME of its own) doesn't wait for it
my $fresh_lib = cli(clean => 1);
my $inner = $tmp->child("innersh");
$inner->spew(<<'SH');
#!/bin/sh
perl -e 'alarm 120; exec @ARGV' "$BEAD_BIN" lib install -L "$LOOK_LIB" Try::Tiny@0.31 >/dev/null 2>&1
echo "inner $?" > "$LOOK_OUT"
SH
chmod 0755, $inner;
{
    local $ENV{SHELL} = "$inner";
    local $ENV{BEAD_BIN} = Bead::Test::bead_bin();
    local $ENV{LOOK_LIB} = $fresh_lib->dir->child("inner")->stringify;
    $fresh_lib->run_ok("lib", "look", "Try::Tiny\@0.31");
    is $out->exists && $out->slurp, "inner 0\n", "an install from the look's shell finishes (no lock to wait for)";
    ok $fresh_lib->dir->child("inner/lib/perl5/Try/Tiny.pm")->exists, "and installs";
    $out->remove if $out->exists;
}

# two targets (bead lib look takes one; the cpanm front end's --look more): their shells
# one after the other, never two at once
my $one = $tmp->child("onesh");
$one->spew(<<'SH');
#!/bin/sh
mkdir "$LOOK_OUT.busy" 2>/dev/null || { echo overlap >> "$LOOK_OUT"; exit 0; }
sleep 1
basename "$(pwd)" >> "$LOOK_OUT"
rmdir "$LOOK_OUT.busy"
SH
chmod 0755, $one;
{
    local $ENV{SHELL} = "$one";
    $lib->run_ok("cpanm", "--look", "Try::Tiny\@0.30", "Class::Tiny\@1.008");
    my @seen = $out->exists ? $out->lines({ chomp => 1 }) : ();
    is_deeply [sort @seen], ["Class-Tiny-1.008", "Try-Tiny-0.30"], "both shells ran, one at a time" or diag "@seen";
    $out->remove if $out->exists;
}

done_testing;
