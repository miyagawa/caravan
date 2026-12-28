# caravan: an exact pin of an older release of a dist (Caravan::Test::Sib == 1.0) when another of
# its packages (Caravan::Test::Sib::Escape) is reached through a dependency, and a newer build
# of the dist (Caravan-Test-Sib-2.0) is already in the artifact repository: the first install
# takes the pinned release for both, rather than asking for the newer release of the other
# package and failing with "no release of Caravan::Test::Sib satisfies == 1.0".
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Sib', '1.0', packages => { 'Caravan::Test::Sib::Escape' => '1.0' });
$web->release('Caravan-Test-Sib', '2.0', packages => { 'Caravan::Test::Sib::Escape' => '2.0' });
$web->release('Caravan-Test-User', '1.0', requires => { 'Caravan::Test::Sib::Escape' => '0' });
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $app = cli(clean => 1);
$app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::User';\n");
$app->run_ok("install");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Sib-2\.0$/m, "the newest release is built first";

$app->dir->child('cpanfile.snapshot')->remove;
$app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Sib', '== 1.0';\nrequires 'Caravan::Test::User';\n");
$app->run("install");
is $app->exit_code, 0, "an exact pin of the older release installs on the first run" or diag $app->stderr;
unlike $app->stderr, qr/no release of Caravan::Test::Sib satisfies/, "... with no false 'no release' error";
my $snap = $app->dir->child('cpanfile.snapshot');
ok $snap->exists && $snap->slurp =~ /^  Caravan-Test-Sib-1\.0$/m, "... pinning the release for both packages";
ok !($snap->exists && $snap->slurp =~ /^  Caravan-Test-Sib-2\.0$/m), "... and not the newer one";

# an upper bound rules the newest release out the same way
$app->dir->child('cpanfile.snapshot')->remove;
$app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Sib', '< 2';\nrequires 'Caravan::Test::User';\n");
$app->run("install");
is $app->exit_code, 0, "an upper bound below the newest release installs on the first run" or diag $app->stderr;
ok $snap->exists && $snap->slurp =~ /^  Caravan-Test-Sib-1\.0$/m && $snap->slurp !~ /^  Caravan-Test-Sib-2\.0$/m, "... the release that fits, for both packages";

done_testing;
