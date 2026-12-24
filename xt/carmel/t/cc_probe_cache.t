# bead: once bead knows this perl can build XS, configure steps get Bead::HasCompiler,
# which answers ExtUtils::HasCompiler's plain question without compiling (PER-54).
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli(clean => 1);
my $mark = $app->dir->child("mark.txt");
$app->dir->child("Probe-Use-0.01/lib/Probe")->mkpath;
$app->write_file("Probe-Use-0.01/lib/Probe/Use.pm", "package Probe::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Probe-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
my $ok = eval { require ExtUtils::HasCompiler; ExtUtils::HasCompiler::can_compile_loadable_object(quiet => 1) };
open my $f, '>>', $ENV{BEAD_XT_MARK} or die $!;
print $f ($INC{'ExtUtils/HasCompiler.pm'} || 'none'), " ", ($ok ? 1 : 0), "\n";
close $f;
WriteMakefile(NAME => 'Probe::Use', VERSION => '0.01');
PL
local $ENV{BEAD_XT_MARK} = "$mark";
# the probe runs in the background: give it a run to finish, then it's cached
$app->cmd_ok($bead, "cpm", "install", "-L", "lib", "./Probe-Use-0.01");
sleep 2;
$app->cmd_ok($bead, "cpm", "install", "--reinstall", "-L", "lib", "./Probe-Use-0.01");
my @lines = $mark->lines({ chomp => 1 });
like $lines[-1], qr{Bead/HasCompiler\.pm 1$}, "the second configure gets bead's answer";

done_testing;
