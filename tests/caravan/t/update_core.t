# caravan: a no-argument `caravan update` leaves on core what core satisfied before it (PER-182).
# One pinned from CPAN keeps updating, whatever core has, and naming it
# takes CPAN's release. The releases are a stand-in CPAN's (Caravan::Test::Web): Time::Local
# 1.28, older than any recent perl's core, and 99.0, newer than any perl's.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Time-Local', '1.28');
$web->release('Time-Local', '99.0');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $cpanfile = "mirror '" . $web->mirror . "';\nrequires 'Time::Local';\n";

my $app = cli(clean => 1);
my $snapshot = sub { $app->dir->child('cpanfile.snapshot')->slurp };
$app->write_cpanfile($cpanfile);
$app->run_ok("install");
unlike $snapshot->(), qr/Time-Local/, "install leaves it to core";

$app->run_ok("update");
unlike $snapshot->(), qr/Time-Local/, "a plain update keeps it on core, not CPAN's latest";

$app->run_ok("update", "Time::Local");
like $snapshot->(), qr/^  Time-Local-99\.0$/m, "naming it takes CPAN's release";

# an empty snapshot first, then the requirement (from Carmel's t/update_core.t): still core's
{
    my $later = cli(clean => 1);
    $later->write_cpanfile("mirror '" . $web->mirror . "';\n");
    $later->run_ok("install");
    $later->write_cpanfile($cpanfile);
    $later->run_ok("install");
    unlike $later->dir->child('cpanfile.snapshot')->slurp, qr/Time-Local/, "added to a project with a snapshot: left to core";
    $later->run_ok("list");
    unlike $later->stdout, qr/^Time::Local /m, "... and not listed";
    $later->run_ok("update");
    unlike $later->dir->child('cpanfile.snapshot')->slurp, qr/Time-Local/, "a plain update keeps it on core (Carmel's update took CPAN's)";
    $later->run_ok("update", "Time::Local");
    $later->run_ok("list");
    like $later->stdout, qr/^Time::Local \(99\.0\)$/m, "naming it takes CPAN's, and list has it";
}

# pinned from CPAN now: a plain update keeps updating it, whether this perl's core is
# older, the same or newer than the pin (core_over_pin.t), so the snapshot is the same on
# every perl
$app->run_ok("update", 'Time::Local@1.28');
like $snapshot->(), qr/^  Time-Local-1\.28$/m, "pinned back to 1.28";
$app->run_ok("update");
like $snapshot->(), qr/^  Time-Local-99\.0$/m, "a plain update moves a pinned one to the latest";

done_testing;
