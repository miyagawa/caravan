# bead: a requirement that narrows a module while its first lookup is still running (PER-117).
# X requires Try::Tiny, Y requires Try::Tiny '< 0.30' a second later (its Makefile.PL sleeps).
# X's lookup is held open until Y's requirement has arrived, so it picks the latest; Y must
# not take that pick, which its dependency check would reject, costing another engine round.
use strict;
use File::Temp ();
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
my $dir = $app->dir;

my $dist = sub {
    my ($name, $req, $sleep) = @_;
    my $build = $dir->child("build/$name-1.0");
    $build->child("lib")->mkpath;
    $build->child("lib/$name.pm")->spew("package $name;\nour \$VERSION = '1.0';\n1;\n");
    $build->child('Makefile.PL')->spew(
        ($sleep ? "sleep $sleep;\n" : "")
        . qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$name", VERSION_FROM => "lib/$name.pm", PREREQ_PM => { 'Try::Tiny' => '$req' });\n}
    );
    $dir->child('patches')->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $dir->child("patches/$name-1.0.tar.gz"), "$name-1.0") == 0 or die;
};
$dist->("X", "0", 0);
$dist->("Y", "< 0.30", 1);

$app->write_cpanfile("requires 'X', url => 'patches/X-1.0.tar.gz';\nrequires 'Y', url => 'patches/Y-1.0.tar.gz';\n");
{
    local $ENV{BEAD_TRACE} = 1;
    local $ENV{BEAD_TEST_HOLD_RESOLVE} = 'Try::Tiny';
    # an empty artifact repository, so Try::Tiny is looked up; the harness sets BEAD_HOME for each
    # command, and env sets the empty one after it
    $app->cmd_ok("env", "BEAD_HOME=" . File::Temp::tempdir(CLEANUP => 1), $bead, "install");
}
my @runs = $app->stderr =~ /\] engine run$/mg;
is scalar @runs, 1, "one engine round" or diag $app->stderr;
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.29$/m, "Try::Tiny below 0.30 for both";

done_testing;
