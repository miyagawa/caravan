# caravan: a bad archive in the download cache (an error page saved as .tar.gz) isn't reused
# forever: one that fails to unpack, or doesn't match cpanfile.snapshot.sha256, is taken
# out of the cache and downloaded again.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


# its own cache and build repository: the shared ones are in use by the other tests
my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->run_ok("install");

my $state = $app->dir->child('.state');
my $cached = $state->child('cache/dists/cpan/E/ET/ETHER/Try-Tiny-0.30.tar.gz');
ok -s $cached, "the archive is cached" or diag `find $state/cache`;
my $good = $cached->slurp_raw;

my $built = sub {
    my $builds = $state->child('caravan-home/builds');
    grep { -d $_->child('Try-Tiny-0.30/blib') } map { $_->is_dir ? $_->children : () } $builds->is_dir ? $builds->children : ();
};

my $spoil = sub {
    $cached->spew_raw("<html><body>502 Bad Gateway</body></html>\n");
    $state->child('caravan-home/builds')->remove_tree({ safe => 0 });
};

subtest 'an archive that fails to unpack' => sub {
    local $ENV{CARAVAN_NO_INTEGRITY} = 1;
    $spoil->();
    $app->run_ok("install");
    like $app->stderr, qr/^Installed 1 dist .*\(built 1\)$/m, "Try-Tiny-0.30 is built again";
    ok $built->(), "its artifact is back in the repository";
    is $cached->slurp_raw, $good, "the cache has the good archive again";
};

subtest 'an archive that fails its hash' => sub {
    ok -e $app->dir->child('cpanfile.snapshot.sha256'), "the hash is locked";
    $spoil->();
    $app->run_ok("install");
    like $app->stderr, qr/^Installed 1 dist .*\(built 1\)$/m, "Try-Tiny-0.30 is built again";
    ok $built->(), "its artifact is back in the repository";
    is $cached->slurp_raw, $good, "the cache has the good archive again";
};

done_testing;
