# caravan: once caravan knows this perl can build XS, configure steps get Caravan::HasCompiler,
# which answers ExtUtils::HasCompiler's plain question without compiling (PER-54).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli(clean => 1, cc_probe => 1);   # the probe answers into this test's own cache
my $mark = $app->dir->child("mark.txt");
$app->dir->child("Probe-Use-0.01/lib/Probe")->mkpath;
$app->write_file("Probe-Use-0.01/lib/Probe/Use.pm", "package Probe::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Probe-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
my $ok = eval { require ExtUtils::HasCompiler; ExtUtils::HasCompiler::can_compile_loadable_object(quiet => 1) };
open my $f, '>>', $ENV{CARAVAN_TEST_MARK} or die $!;
print $f ($INC{'ExtUtils/HasCompiler.pm'} || 'none'), " ", ($ok ? 1 : 0), "\n";
close $f;
WriteMakefile(NAME => 'Probe::Use', VERSION => '0.01');
PL
local $ENV{CARAVAN_TEST_MARK} = "$mark";
# the probe runs in the background, and writes its answer into this test's own cache
$app->run_ok("lib", "install", "-L", "lib", "./Probe-Use-0.01");
my $cache = $app->dir->child(".state/cache");
my $probe;
for (1 .. 300) {
    ($probe) = grep { $_->basename =~ /^cc-probe-[0-9a-f]+$/ } ($cache->is_dir ? $cache->children : ());
    last if $probe;
    select undef, undef, undef, 0.1;
}
ok $probe, "the probe's answer is cached in the test's cache dir" or diag `ls -la $cache`;
is $probe && $probe->slurp =~ s/\s+//gr, "1", "this perl can build XS";
$app->run_ok("lib", "install", "--reinstall", "-L", "lib", "./Probe-Use-0.01");
my @lines = $mark->lines({ chomp => 1 });
like $lines[-1], qr{Caravan/HasCompiler\.pm 1$}, "the second configure gets caravan's answer";

# the answer is read from the cache: one that says no compiler takes Caravan::HasCompiler away
$probe->spew("0") if $probe;
$app->run_ok("lib", "install", "--reinstall", "-L", "lib", "./Probe-Use-0.01");
@lines = $mark->lines({ chomp => 1 });
unlike $lines[-1], qr{Caravan/HasCompiler\.pm}, "a cached no is what the third configure gets";

done_testing;
