# bead: a no-argument `bead update` leaves on core what core satisfied before it (PER-182).
# One pinned from CPAN keeps updating, and naming it takes CPAN's release.
use strict;
use Module::CoreList ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my %core = %{ $Module::CoreList::version{$]} };
plan skip_all => "core Time::Local is already 1.35 or newer" if $core{'Time::Local'} >= 1.35;

my $app = cli();
my $snapshot = sub { $app->dir->child('cpanfile.snapshot')->slurp };
$app->write_cpanfile("requires 'Time::Local';\n");
$app->cmd_ok($bead, "install");
unlike $snapshot->(), qr/Time-Local/, "install leaves it to core";

$app->cmd_ok($bead, "update");
unlike $snapshot->(), qr/Time-Local/, "a plain update keeps it on core, not CPAN's latest";

$app->cmd_ok($bead, "update", "Time::Local");
like $snapshot->(), qr/^  Time-Local-1\.35$/m, "naming it takes CPAN's release";

# pinned from CPAN now: a plain update keeps updating it
$app->cmd_ok($bead, "update", 'Time::Local@1.28');
like $snapshot->(), qr/^  Time-Local-1\.28$/m, "pinned back to 1.28";
$app->cmd_ok($bead, "update");
like $snapshot->(), qr/^  Time-Local-1\.35$/m, "a plain update moves a pinned one to the latest";

done_testing;
