# caravan: a requirement that narrows a module while its first lookup is still running (PER-117).
# X requires Try::Tiny, Y requires Try::Tiny '< 0.30' a second later (its Makefile.PL sleeps).
# X's lookup is held open until Y's requirement has arrived, so it picks the latest; Y must
# not take that pick, which its dependency check would reject, costing another engine round.
use strict;
use File::Temp ();
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
my $dir = $app->dir;

my $dist = sub {
    my ($name, $req, $sleep) = @_;
    my $build = $dir->child("build/$name-1.0");
    $build->child("lib")->mkpath;
    $build->child("lib/$name.pm")->spew("package $name;\nour \$VERSION = '1.0';\n1;\n");
    # the requirement goes into MYMETA after WriteMakefile: perl 5.24's ExtUtils::MakeMaker
    # (7.10) can't parse a range in PREREQ_PM, and writes 0 for it
    $build->child('Makefile.PL')->spew(
        ($sleep ? "sleep $sleep;\n" : "")
        . qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$name", VERSION_FROM => "lib/$name.pm", PREREQ_PM => { 'Try::Tiny' => 0 });\n}
        . qq{for my \$f ("MYMETA.json", "MYMETA.yml") { local \@ARGV = (\$f); local \$^I = ""; while (<>) { s/(Try::Tiny"?\\s*:\\s*)(["'])0\\2/\$1\$2$req\$2/; print } }\n}
    );
    $dir->child('patches')->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $dir->child("patches/$name-1.0.tar.gz"), "$name-1.0") == 0 or die;
};
$dist->("X", "0", 0);
$dist->("Y", "< 0.30", 1);

$app->write_cpanfile("requires 'X', url => 'patches/X-1.0.tar.gz';\nrequires 'Y', url => 'patches/Y-1.0.tar.gz';\n");
{
    local $ENV{CARAVAN_TRACE} = 1;
    local $ENV{CARAVAN_TEST_HOLD_RESOLVE} = 'Try::Tiny';
    # an empty artifact repository, so Try::Tiny is looked up; the harness sets CARAVAN_HOME for each
    # command, and env sets the empty one after it
    $app->cmd_ok("env", "CARAVAN_HOME=" . File::Temp::tempdir(CLEANUP => 1), $caravan, "install");
}
my @runs = $app->stderr =~ /\] engine run$/mg;
is scalar @runs, 1, "one engine round" or diag $app->stderr;
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.29$/m, "Try::Tiny below 0.30 for both";

done_testing;
