# caravan: `caravan look MODULE` opens $SHELL in the build directory of the project's pinned
# build, as `carmel look` does; `caravan lib look MODULE` unpacks the release afresh in a work
# directory and opens $SHELL there, as `cpanm --look` does. A fake shell records where it
# was started and what was there.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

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
like $cwd, qr{/builds/.*/Try-Tiny-0\.30$}, "caravan look: the pinned build's directory";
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
isnt $fresh->exit_code, 0, "caravan look before caravan install";
like $fresh->stderr, qr/caravan install/, "says to run caravan install first";
ok !$out->exists, "no shell";

{
    local $ENV{SHELL} = "";
    $app->run("look", "Try::Tiny");
    isnt $app->exit_code, 0, "no SHELL";
    like $app->stderr, qr/SHELL isn't set/;
}

# outside a project: a fresh unpack in caravan's work directory
my $lib = cli();
$lib->run_ok("lib", "look", "Try::Tiny\@0.29");
($cwd, $files) = $looked->();
like $cwd, qr{/work/[^/]+/.*/Try-Tiny-0\.29$}, "caravan lib look: an unpack in the work directory";
ok $files->{"Makefile.PL"}, "the release's files";
ok !$files->{blib}, "not built";
ok -d $cwd, "left there after the shell exits";
like $lib->stderr, qr/^Entering \Q$cwd\E with \Q$shell\E$/m, "says where";

$lib->run_ok("lib", "look", "Try::Tiny>=0.20,<0.30");
($cwd) = $looked->();
like $cwd, qr{/Try-Tiny-0\.29$}, "a version range";

my $tarball = $tmp->child("Caravan-Look-Test-1.tar.gz");
my $src = $tmp->child("src/Caravan-Look-Test-1");
$src->child("lib/Caravan/Look")->mkpath;
$src->child("Makefile.PL")->spew(qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "Caravan::Look::Test", VERSION => "1");\n});
$src->child("lib/Caravan/Look/Test.pm")->spew(qq{package Caravan::Look::Test;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $tmp->child("src"), "-czf", $tarball, "Caravan-Look-Test-1") == 0 or die "tar failed";
$lib->run_ok("lib", "look", "$tarball");
($cwd, $files) = $looked->();
like $cwd, qr{/Caravan-Look-Test-1$}, "a tarball";
ok $files->{lib};

$lib->run_ok("lib", "look", "--dev", "CPAN::Test::Dummy::Perl5::Developer");
($cwd) = $looked->();
like $cwd, qr{/CPAN-Test-Dummy-Perl5-Developer-0\.01_01$}, "--dev: a developer release";

$lib->run("lib", "look", "No::Such::Module::For::Caravan");
isnt $lib->exit_code, 0, "a module that isn't on CPAN";
ok !$out->exists;

{
    local $ENV{SHELL} = "";
    $lib->run("lib", "look", "Try::Tiny");
    isnt $lib->exit_code, 0, "no SHELL";
    like $lib->stderr, qr/SHELL isn't set/;
}

# a Ctrl-C at the shell's prompt is the shell's: caravan, waiting for it, carries on. The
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
    $cli->cmd("perl", "-e", 'setpgrp(0, 0); exec @ARGV', Caravan::Test::caravan_bin(), @args);
    is $cli->exit_code, 0, "$name: caravan survives the Ctrl-C" or diag $cli->stderr;
    is $out->exists && $out->slurp, "trapped\nafter\n", "$name: the shell had it";
    $out->remove;
}

# a look takes no build lock: from its shell, a `caravan lib install` of the same release
# (not built yet: a CARAVAN_HOME of its own) doesn't wait for it
my $fresh_lib = cli(clean => 1);
my $inner = $tmp->child("innersh");
$inner->spew(<<'SH');
#!/bin/sh
perl -e 'alarm 120; exec @ARGV' "$CARAVAN_BIN" lib install -L "$LOOK_LIB" Try::Tiny@0.31 >/dev/null 2>&1
echo "inner $?" > "$LOOK_OUT"
SH
chmod 0755, $inner;
{
    local $ENV{SHELL} = "$inner";
    local $ENV{CARAVAN_BIN} = Caravan::Test::caravan_bin();
    local $ENV{LOOK_LIB} = $fresh_lib->dir->child("inner")->stringify;
    $fresh_lib->run_ok("lib", "look", "Try::Tiny\@0.31");
    is $out->exists && $out->slurp, "inner 0\n", "an install from the look's shell finishes (no lock to wait for)";
    ok $fresh_lib->dir->child("inner/lib/perl5/Try/Tiny.pm")->exists, "and installs";
    $out->remove if $out->exists;
}

done_testing;
