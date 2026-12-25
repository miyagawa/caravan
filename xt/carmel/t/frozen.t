# bead: install --frozen takes every module from cpanfile.snapshot and writes neither the
# snapshot nor its sha256 lock. A new requirement is refused even when another project
# already built it into the artifact repository.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $other = cli();
$other->write_cpanfile("requires 'Hash::MultiValue';\n");
$other->run_ok("install");    # Hash::MultiValue is in the shared artifact repository now

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");
my $snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw;

$app->run_ok("install", "--frozen");
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock untouched";

$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n");
$app->run_fails("install", "--frozen");
like $app->stderr, qr/Hash::MultiValue \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "still untouched";

done_testing;
