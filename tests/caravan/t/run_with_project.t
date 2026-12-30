# caravan: `caravan run --with` in a project (PER-139) adds the extras to the project's modules, in
# one environment: the snapshot's versions are hard pins, the extras and what they need are
# added, and nothing is written into the project. A requirement the snapshot rules out stops
# the run, naming both versions. A script's block and --script stay self-contained.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

delete $ENV{CARAVAN_PERL};

# a stand-in for public CPAN (Caravan::Test::Web), so the latest Try::Tiny stays 0.32 when CPAN
# has a newer one
my $web = Caravan::Test::Web->new;
$web->release('Try-Tiny', $_) for '0.30', '0.31', '0.32';
$web->release('Class-Tiny', '1.008');
$web->public_index;
local $ENV{CARAVAN_TEST_WEB} = $web->dir;

my $probe = 'print eval { require Try::Tiny; 1 } ? "Try::Tiny $Try::Tiny::VERSION\n" : "no Try::Tiny\n"; '
  . 'print eval { require Class::Tiny; 1 } ? "Class::Tiny\n" : "no Class::Tiny\n";';
my $block = sub { "=begin cpanfile\n\n$_[0]\n=end cpanfile\n\n=cut\n\n" };

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Class::Tiny';\n");
$app->run_ok("install");
my %before = map { $_ => $app->dir->child($_)->slurp_raw } qw(cpanfile cpanfile.snapshot);

$app->run("run", "--with", "Try::Tiny", "-e", $probe);
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nClass::Tiny\n", "the project's modules and the extra, together";
like $app->stderr, qr/Try-Tiny/, "the extra is installed, on stderr";
is $app->dir->child($_)->slurp_raw, $before{$_}, "$_ is as it was" for qw(cpanfile cpanfile.snapshot);

$app->run("run", "--with", "Try::Tiny", "-e", $probe);
is $app->stdout, "Try::Tiny 0.32\nClass::Tiny\n", "a second run";
is $app->stderr, "", "uses the cached environment";

$app->run("run", "-e", $probe);
is $app->stdout, "no Try::Tiny\nClass::Tiny\n", "without --with, the project's modules only";

# a script with a block stays its own environment: --with adds to the block, not the project
$app->write_file("app.pl", $block->("requires 'Try::Tiny';\n") . "$probe\n");
$app->run("run", "--with", "Try::Tiny", "app.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\n", "a block is self-contained, with --with or not";
$app->write_file("plain.pl", "$probe\n");
$app->run("run", "--script", "--with", "Try::Tiny", "plain.pl");
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\n", "--script too";

# the snapshot pins Try::Tiny 0.31, which the cpanfile allows: --with can't move it
my $pin = cli(clean => 1);
$pin->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$pin->run_ok("install");
$pin->write_cpanfile("requires 'Try::Tiny';\n");
$pin->run_ok("install");
like $pin->dir->child("cpanfile.snapshot")->slurp, qr/Try-Tiny-0\.31/, "the snapshot keeps 0.31";

$pin->run("run", "--with", "Try::Tiny", "-e", $probe);
is $pin->exit_code, 0 or diag $pin->stderr;
is $pin->stdout, "Try::Tiny 0.31\nno Class::Tiny\n", "an extra the project has: the project's version";

$pin->run("run", "--with", "Try::Tiny>=0.32", "-e", $probe);
isnt $pin->exit_code, 0, "a version the snapshot rules out stops the run";
is $pin->stdout, "", "and runs nothing";
like $pin->stderr, qr/== 0\.31 +the project's cpanfile\.snapshot \(Try-Tiny-0\.31\)/, "naming the project's version and where it's from";
like $pin->stderr, qr/>= 0\.32 +--with\n/, "and the one --with asks for";
like $pin->stderr, qr/caravan add/, "and how to let it change";
like $pin->dir->child("cpanfile.snapshot")->slurp, qr/Try-Tiny-0\.31/, "the snapshot is as it was";

# --cpanfile: --with adds to that cpanfile's project
my $named = cli(clean => 1);
$named->write_cpanfile("requires 'Try::Tiny';\n");
$named->write_file("cpanfile.dev", "requires 'Class::Tiny';\n");
$named->run("run", "--cpanfile", "cpanfile.dev", "--with", "Try::Tiny", "-e", $probe);
is $named->exit_code, 0 or diag $named->stderr;
is $named->stdout, "Try::Tiny 0.32\nClass::Tiny\n", "the named cpanfile's modules, and the extra";
ok !$named->dir->child("cpanfile.snapshot")->exists, "the default cpanfile's project isn't installed";

done_testing;
