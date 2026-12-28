# caravan: cpanfile.snapshot.sha256 locks the archives' hashes; an artifact or a download
# that doesn't match is refused before anything is written.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");

my $lock = $app->dir->child('cpanfile.snapshot.sha256');
like $lock->slurp, qr{^[0-9a-f]{64}  E/ET/ETHER/Try-Tiny-[\d.]+\.tar\.gz$}m, "the archive's hash is locked";

my $good = $lock->slurp;
(my $bad = $good) =~ s/^([0-9a-f])/$1 eq '0' ? '1' : '0'/e;
$lock->spew($bad);
$app->dir->child('.caravan')->remove_tree;
$app->run_fails("install");
like $app->stderr, qr/was built from an archive with sha256/;
ok !-e $app->dir->child('.caravan/Caravan/Setup.pm'), "nothing written: no Caravan/Setup.pm";
ok !-e $app->dir->child('.caravan/env.json'), "and no env.json";

$lock->spew($good);
$app->run_ok("install");

# an install cut short after the .sha256 rename, before the snapshot's: the .sha256 hashes
# an archive the snapshot doesn't have
$lock->spew($good . ("0" x 64) . "  E/EX/EXAMPLE/Not-In-Snapshot-1.0.tar.gz\n");
$app->run_fails("install", "--frozen");
like $app->stderr, qr{cpanfile\.snapshot\.sha256 lists E/EX/EXAMPLE/Not-In-Snapshot-1\.0\.tar\.gz, which \S*cpanfile\.snapshot doesn't have: the two don't belong together\. An install cut short between writing them leaves the \.sha256 new and the snapshot old\. Run `\w+ install` without --frozen}, "a half-published lock is named, with what to do" or diag $app->stderr;
$app->run_ok("install");
is $lock->slurp, $good, "an install without --frozen writes it again";

{
    local $ENV{CARAVAN_NO_INTEGRITY} = 1;
    $lock->remove;
    $app->run_ok("install");
    ok !-e $lock, "CARAVAN_NO_INTEGRITY=1 writes no lock";
}

done_testing;
