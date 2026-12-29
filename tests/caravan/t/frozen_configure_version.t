# caravan: a dist's configure can write the version of a configure dependency it ran with into
# MYMETA, above the one the dist's META asks for (ExtUtils::MakeMaker::CPANfile does). A
# build made with a newer one than a snapshot pins is still good for that snapshot: install
# --frozen gives the same result whatever builds there are (#2).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $makefile = <<'PL';
use ExtUtils::MakeMaker;
use Caravan::Test::Conf;
WriteMakefile(
    NAME => "Caravan::Test::ConfUser", VERSION => "1.0",
    CONFIGURE_REQUIRES => { "Caravan::Test::Conf" => $Caravan::Test::Conf::VERSION },
);
PL
# as ExtUtils::MakeMaker::CPANfile leaves it: its own version, in place of META's
$makefile .= <<'PL';
my $json = do { open my $fh, "<", "MYMETA.json" or die $!; local $/; <$fh> };
$json =~ s/("Caravan::Test::Conf"\s*:\s*)"[^"]*"/$1"$Caravan::Test::Conf::VERSION"/ or die "no Conf in MYMETA";
open my $out, ">", "MYMETA.json" or die $!;
print $out $json;
close $out;
PL

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Conf', '1.1');
$web->release('Caravan-Test-ConfUser', '1.0', configure_requires => { 'Caravan::Test::Conf' => '1.0' }, makefile => $makefile);
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $app = cli(clean => 1);
my $snapshot = $app->dir->child('cpanfile.snapshot');
my $sums = $app->dir->child('cpanfile.snapshot.sha256');
$app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::ConfUser';\n");
$app->run_ok("install");
like $snapshot->slurp, qr/^  Caravan-Test-Conf-1\.1$/m, "a snapshot with the older configure dependency";
my($old, $old_sums) = ($snapshot->slurp, $sums->slurp);

# a newer release of it, and the dist built with that
$web->release('Caravan-Test-Conf', '1.2');
my $home = $app->dir->child('.state/home-newer');
my $caravan = Caravan::Test::caravan_bin();
$_->remove for $snapshot, $sums;
$app->cmd_ok("env", "CARAVAN_HOME=$home", $caravan, "install");
my $new = $snapshot->slurp;
like $new, qr/^  Caravan-Test-Conf-1\.2$/m, "the dist is built with the newer one";
like $new, qr/^      Caravan::Test::Conf 1\.0$/m, "the snapshot has the version its META asks for";
my($mymeta) = glob "$home/builds/*/*/Caravan-Test-ConfUser-1.0/blib/meta/MYMETA.json";
like Path::Tiny::path($mymeta)->slurp, qr/"Caravan::Test::Conf"\s*:\s*"1\.2"/, "its MYMETA has the version it was configured with";

# the older snapshot, with that build there
$snapshot->spew($old);
$sums->spew($old_sums);
$app->cmd("env", "CARAVAN_HOME=$home", $caravan, "install", "--frozen");
is $app->exit_code, 0, "install --frozen with the older pin takes the build" or diag $app->stderr;
is $snapshot->slurp, $old, "the snapshot is as it was";

# and a build with the older one gives the same requirement
like $old, qr/^      Caravan::Test::Conf 1\.0$/m, "whichever one configured the build";

done_testing;
