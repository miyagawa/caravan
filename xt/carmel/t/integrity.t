# copper: cpanfile.snapshot.sha256 locks the archives' hashes; an artifact or a download
# that doesn't match is refused before anything is written.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");

my $lock = $app->dir->child('cpanfile.snapshot.sha256');
like $lock->slurp, qr{^[0-9a-f]{64}  E/ET/ETHER/Try-Tiny-[\d.]+\.tar\.gz$}m, "the archive's hash is locked";

my $good = $lock->slurp;
(my $bad = $good) =~ s/^([0-9a-f])/$1 eq '0' ? '1' : '0'/e;
$lock->spew($bad);
$app->dir->child('.carmel')->remove_tree;
$app->run_fails("install");
like $app->stderr, qr/was built from an archive with sha256/;
ok !-e $app->dir->child('.carmel/MySetup.pm'), "nothing written";

$lock->spew($good);
$app->run_ok("install");

{
    local $ENV{COPPER_NO_INTEGRITY} = 1;
    $lock->remove;
    $app->run_ok("install");
    ok !-e $lock, "COPPER_NO_INTEGRITY=1 writes no lock";
}

done_testing;
