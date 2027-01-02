# caravan: `caravan install` skips the root cpanfile's recommends and suggests, and names them in
# one line on stderr with what to do instead. Not a dependency's, not one the cpanfile also
# requires, or that a dependency
# or core provides, and not with -q.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $src = File::Temp::tempdir(CLEANUP => 1);
mkdir "$src/lib"; mkdir "$src/lib/Caravan";
open my $pm, ">", "$src/lib/Caravan/RecDep.pm" or die; print $pm "package Caravan::RecDep; our \$VERSION = '0.01'; 1;\n"; close $pm;
open my $mf, ">", "$src/Makefile.PL" or die;
print $mf <<'MF';
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Caravan::RecDep', VERSION => '0.01', META_MERGE => { 'meta-spec' => { version => 2 },
    prereqs => { runtime => { recommends => { 'Caravan::DepRecommends' => 0 } } } });
MF
close $mf;
my $dep = "requires 'Caravan::RecDep', url => 'file://$src';\n";
my $advice = qr/inside a cpanfile `feature` if they're optional$/m;

my $app = cli(clean => 1);
$app->write_cpanfile($dep);
$app->run_ok("install");
unlike $app->stderr, qr/Skipped|DepRecommends/, "a dependency's recommends aren't named" or diag $app->stderr;

$app->write_cpanfile($dep . <<'CF');
recommends 'Caravan::RecB';
recommends 'Caravan::RecDep';
recommends 'strict';
recommends 'perl', '5.008';
recommends 'Carp', '999';
suggests 'Caravan::Sug';
on test => sub { recommends 'Caravan::RecA' };
on configure => sub { recommends 'Caravan::RecConfigure' };
feature 'extra', 'extra' => sub { recommends 'Caravan::RecFeature' };
CF
$app->run_ok("install");
like $app->stderr, qr/^Skipped the cpanfile's recommends Caravan::RecA, Caravan::RecB, Carp; suggests Caravan::Sug\. To install them, change the `recommends` and `suggests` lines to `requires`, $advice/m,
    "names the skipped ones, not what's required, in core or in a feature not selected" or diag $app->stderr;
is $app->stdout, "", "on stderr";
is scalar(() = $app->stderr =~ /Skipped/g), 1, "once";

$app->run_ok("install", "--frozen", "--feature", "extra");
like $app->stderr, qr/^Skipped the cpanfile's recommends .*Caravan::RecFeature/m, "--frozen, and a selected feature's" or diag $app->stderr;

# Try::Tiny comes with Test::Fatal
$app->write_cpanfile("requires 'Test::Fatal';\nrecommends 'Try::Tiny';\n");
$app->run_ok("install");
unlike $app->stderr, qr/Skipped/, "not one a dependency brings in" or diag $app->stderr;
$app->write_cpanfile("requires 'Test::Fatal';\nrecommends 'Try::Tiny', '999';\n");
$app->run_ok("install");
like $app->stderr, qr/^Skipped the cpanfile's recommends Try::Tiny\. /m, "unless its version is too old" or diag $app->stderr;

$app->run_ok("install", "-q");
is $app->stdout . $app->stderr, "", "-q: nothing";

# cpanm --installdeps . is caravan lib installdeps, which takes --with-recommends
$app->write_cpanfile("requires 'Test::Fatal';\nrecommends 'Try::Tiny';\n");
$app->run("cpanm", "-n", "-L", "local", "--installdeps", ".", "--with-recommends");
is $app->exit_code, 0, "cpanm --installdeps . --with-recommends" or diag $app->stderr;
like $app->stderr, qr/^Installed \d+ dists? into /m, "installs them";
unlike $app->stderr, qr/Skipped/, "and says nothing of skipped ones";

done_testing;
