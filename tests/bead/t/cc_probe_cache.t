# bead: once bead knows this perl can build XS, configure steps get Bead::HasCompiler,
# which answers ExtUtils::HasCompiler's plain question without compiling (PER-54).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';


my $app = cli(clean => 1, cc_probe => 1);   # the probe answers into this test's own cache
my $mark = $app->dir->child("mark.txt");
$app->dir->child("Probe-Use-0.01/lib/Probe")->mkpath;
$app->write_file("Probe-Use-0.01/lib/Probe/Use.pm", "package Probe::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Probe-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
my $ok = eval { require ExtUtils::HasCompiler; ExtUtils::HasCompiler::can_compile_loadable_object(quiet => 1) };
open my $f, '>>', $ENV{BEAD_TEST_MARK} or die $!;
print $f ($INC{'ExtUtils/HasCompiler.pm'} || 'none'), " ", ($ok ? 1 : 0), "\n";
close $f;
WriteMakefile(NAME => 'Probe::Use', VERSION => '0.01');
PL
local $ENV{BEAD_TEST_MARK} = "$mark";
# the probe runs in the background: give it a run to finish, then it's cached
$app->run_ok("lib", "install", "-L", "lib", "./Probe-Use-0.01");
sleep 2;
$app->run_ok("lib", "install", "--reinstall", "-L", "lib", "./Probe-Use-0.01");
my @lines = $mark->lines({ chomp => 1 });
like $lines[-1], qr{Bead/HasCompiler\.pm 1$}, "the second configure gets bead's answer";

done_testing;
