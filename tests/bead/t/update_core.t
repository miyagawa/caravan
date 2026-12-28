# bead: a no-argument `bead update` leaves on core what core satisfied before it (PER-182).
# One pinned from CPAN keeps updating (unless core is newer than the pin), and naming it
# takes CPAN's release.
use strict;
use Module::CoreList ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my %core = %{ $Module::CoreList::version{$]} };
plan skip_all => "core Time::Local is already 1.35 or newer" if $core{'Time::Local'} >= 1.35;

my $app = cli();
my $snapshot = sub { $app->dir->child('cpanfile.snapshot')->slurp };
$app->write_cpanfile("requires 'Time::Local';\n");
$app->run_ok("install");
unlike $snapshot->(), qr/Time-Local/, "install leaves it to core";

$app->run_ok("update");
unlike $snapshot->(), qr/Time-Local/, "a plain update keeps it on core, not CPAN's latest";

$app->run_ok("update", "Time::Local");
like $snapshot->(), qr/^  Time-Local-1\.35$/m, "naming it takes CPAN's release";

# an empty snapshot first, then the requirement (from Carmel's t/update_core.t): still core's
{
    my $later = cli();
    $later->write_cpanfile('');
    $later->run_ok("install");
    $later->write_cpanfile("requires 'Time::Local';\n");
    $later->run_ok("install");
    unlike $later->dir->child('cpanfile.snapshot')->slurp, qr/Time-Local/, "added to a project with a snapshot: left to core";
    $later->run_ok("list");
    unlike $later->stdout, qr/^Time::Local /m, "... and not listed";
    $later->run_ok("update");
    unlike $later->dir->child('cpanfile.snapshot')->slurp, qr/Time-Local/, "a plain update keeps it on core (Carmel's update took CPAN's)";
    $later->run_ok("update", "Time::Local");
    $later->run_ok("list");
    like $later->stdout, qr/^Time::Local \(1\.35\)$/m, "naming it takes CPAN's, and list has it";
}

# pinned from CPAN now: a plain update keeps updating it, unless this perl's core is newer
# than the pin, which core is used in place of (core_over_pin.t): nothing asks for more
$app->run_ok("update", 'Time::Local@1.28');
like $snapshot->(), qr/^  Time-Local-1\.28$/m, "pinned back to 1.28";
$app->run_ok("update");
if (version->parse($core{'Time::Local'}) > version->parse("1.28")) {
    like $snapshot->(), qr/^  Time-Local-1\.28$/m, "core's is newer than the pin: a plain update keeps it";
} else {
    like $snapshot->(), qr/^  Time-Local-1\.35$/m, "a plain update moves a pinned one to the latest";
}

done_testing;
