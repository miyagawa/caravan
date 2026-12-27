# bead: a newer Module::CoreList is read after it's installed: `cpm install --target-perl V`
# refused because Module::CoreList didn't know perl V works once it does, without
# clearing bead's cache
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $inc = Path::Tiny->tempdir;
my $mirror = File::Temp::tempdir(CLEANUP => 1);
my $lib = File::Temp::tempdir(CLEANUP => 1);

# a Module::CoreList of our own, ahead of perl's, as an upgrade installed into site_perl is
sub corelist {
    my @perls = @_;
    my $versions = join ", ", map { "$_ => { strict => 1 }" } @perls;
    $inc->child("Module")->mkpath;
    $inc->child("Module/CoreList.pm")->spew("package Module::CoreList;\nour \$VERSION = '5." . scalar(@perls) . "';\nour %version = ($versions);\nsub is_deprecated { 0 }\n1;\n");
}

my $app = cli(clean => 1);
local $ENV{PERL5OPT} = "-I$inc";
my @cmd = ($bead, "cpm", "install", "-L", $lib, "--target-perl", "5.98.0", "--mirror", "file://$mirror", "--mirror-only", "Bead::NoSuchModule");

corelist($]);
$app->cmd(@cmd);
like $app->stderr, qr/does not have target perl/, "an old Module::CoreList doesn't know perl 5.98";

corelist($], "5.098");
$app->cmd(@cmd);
unlike $app->stderr, qr/does not have target perl/, "the upgraded one does";
like $app->stderr, qr/FAIL resolve Bead::NoSuchModule/, "and the install goes on to look the module up";

done_testing;
