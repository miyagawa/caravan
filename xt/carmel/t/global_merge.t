# copper: a store install merges requirements across the whole tree before resolving, so a
# cpanfile range bounds the same module deep in the tree: Test::Fatal's Try::Tiny gets the
# cpanfile's '< 0.30' instead of the latest, which would be built and then thrown away.
# Serial roots make the order deterministic (Test::Fatal's tree first).
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '< 0.30';\n");
{
    local $ENV{COPPER_SERIAL_ROOTS} = 1;
    $app->run_ok("install");
}
like $app->dir->child("cpanfile.snapshot")->slurp, qr/^  Try-Tiny-0\.29$/m;
my $home = $app->dir->child('.state/copper-home');
my @built = map { $_->basename } grep { $_->basename =~ /^Try-Tiny-/ } map { $_->children } map { $_->children } $home->child('builds')->children;
is_deeply \@built, ['Try-Tiny-0.29'], "only the version the snapshot uses was built";
is scalar(() = $home->child('work')->children), 1, "one engine pass";

done_testing;
