# caravan: a pin another OS needs survives when the dist that requires it there moves to
# another release (#9). IO::Socket::SSL's Makefile.PL requires Mozilla::CA only on some
# machines; here the other OS's edge is hand-made: the snapshot says Caravan-PR-Lib-1.0
# requires Caravan::PR::MacOnly, which nothing requires here. `caravan update` to 1.1 carries
# the edge over, never the old release's requirement on perl, and `caravan prune` lets it
# go, keeping the other pins at their versions. The releases are a stand-in CPAN (Caravan::Test::Web).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-PR-Lib', '1.0');
$web->release('Caravan-PR-MacOnly', '1.0', requires => { 'Caravan::PR::MacDep' => 0 });
$web->release('Caravan-PR-MacDep', '1.0');
$web->release('Caravan-PR-Here', '1.0');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $pins = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (Caravan-PR-\S+)$/mg ] };
my $entry = sub {
    my($name, $version, %requires) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    "  $name-$version\n    pathname: C/CA/CARAVANTEST/$name-$version.tar.gz\n    provides:\n      $pkg $version\n    requirements:\n"
      . join("", map "      $_ $requires{$_}\n", sort keys %requires) . "      ExtUtils::MakeMaker 0\n";
};

my $app = cli(clean => 1);
my $snapfile = $app->dir->child('cpanfile.snapshot');
$app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008';\nrequires 'Caravan::PR::Lib';\nrequires 'Caravan::PR::Here';\n");
$app->run_ok("install");
is_deeply $pins->($app), [qw(Caravan-PR-Here-1.0 Caravan-PR-Lib-1.0)], "installed";

# as macOS wrote it: Lib-1.0 requires MacOnly there (and a newer perl, and a Here this
# snapshot's pin doesn't satisfy), which pins MacDep too
my $snap = $snapfile->slurp . $entry->('Caravan-PR-MacOnly', '1.0', 'Caravan::PR::MacDep' => 0) . $entry->('Caravan-PR-MacDep', '1.0');
$snap =~ s/^(  Caravan-PR-Lib-1\.0\n(?:    .*\n)*?    requirements:\n)/$1      Caravan::PR::Here 2.0\n      Caravan::PR::MacOnly 0\n      perl 5.036\n/m or die "no Caravan-PR-Lib requirements";
$snapfile->spew($snap);

$web->release('Caravan-PR-Lib', '1.1');
$app->run_ok("update", "Caravan::PR::Lib");
is_deeply $pins->($app), [qw(Caravan-PR-Here-1.0 Caravan-PR-Lib-1.1 Caravan-PR-MacDep-1.0 Caravan-PR-MacOnly-1.0)], "a new release keeps the other OS's pins" or diag $app->stderr;
my $lib = ($snapfile->slurp =~ /^(  Caravan-PR-Lib-1\.1\n(?:    .*\n)*)/m)[0];
like $lib, qr/^      Caravan::PR::MacOnly 0$/m, "and the edge to them";
unlike $lib, qr/^      perl 5\.036$/m, "but not the old release's requirement on perl";
unlike $lib, qr/^      Caravan::PR::Here /m, "nor one the snapshot's pin doesn't satisfy";
$app->run_ok("install", "--frozen");

# a full update keeps them too: nothing here can update the other OS's pins
$web->release('Caravan-PR-Lib', '1.2');
$app->run_ok("update");
is_deeply $pins->($app), [qw(Caravan-PR-Here-1.0 Caravan-PR-Lib-1.2 Caravan-PR-MacDep-1.0 Caravan-PR-MacOnly-1.0)], "a full update keeps them" or diag $app->stderr;

# caravan prune drops what other machines recorded, and updates nothing
$web->release('Caravan-PR-Lib', '1.3');
$app->run_ok("prune");
is_deeply $pins->($app), [qw(Caravan-PR-Here-1.0 Caravan-PR-Lib-1.2)], "caravan prune lets them go, and keeps Lib at 1.2" or diag $app->stderr;
unlike $snapfile->slurp, qr/MacOnly/, "the edge too";
like $app->stderr, qr/^Pruned 2 pins from cpanfile\.snapshot\n - Caravan-PR-MacDep 1\.0\n - Caravan-PR-MacOnly 1\.0$/m, "and says what it dropped";
unlike $app->stderr, qr/^Installed /m, "with no install line: nothing was built";
$app->run_ok("prune");
like $app->stderr, qr/^Nothing to prune in cpanfile\.snapshot$/m, "again: nothing to drop";

$app->run_fails("prune", "Caravan::PR::Lib");
is $app->exit_code, 2, "a usage error";
like $app->stderr, qr/caravan prune takes no modules/, "caravan prune takes no modules";
$app->run_fails("update", "--prune");

done_testing;
