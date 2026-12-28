# bead carmel, the Carmel alias: `carmel install` (bead install), `carmel exec [--] CMD`
# (bead exec -- CMD) and `carmel rollout` (bead install --frozen --local --with-test
# --with-develop, so the test and develop requirements are copied as Carmel's rollout
# copied them). Each is checked by its effect: the snapshot, what exec loads and the
# arguments the command gets, what local/ holds, and what a refused command leaves.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'bead';

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-0.01";
    system("mkdir", "-p", "$dir/lib/" . ($path =~ s{/[^/]+$}{}r)) == 0 or die;
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '0.01'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '0.01');\n";
    close $mf;
    system("tar", "czf", "$src/$name-0.01.tar.gz", "-C", $src, "$name-0.01") == 0 or die;
    "$src/$name-0.01.tar.gz";
}
my %d = map { $_ => dist("Bead-Ro$_") } qw(Run Test Dev);

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Bead::RoRun', url => 'file://$d{Run}';
on test => sub { requires 'Bead::RoTest', url => 'file://$d{Test}' };
on develop => sub { requires 'Bead::RoDev', url => 'file://$d{Dev}' };
CF
$app->write_file("argv.pl", 'print join("|", @ARGV), "\n";' . "\n");

subtest 'carmel install' => sub {
    $app->run_ok("carmel", "install");
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snapshot, qr/^  Bead-Ro$_-0\.01$/m, "the snapshot pins Bead-Ro$_" for qw(Run Test Dev);
    ok !$app->dir->child('local')->exists, "and copies nothing into local/";
};

subtest 'carmel exec' => sub {
    $app->run_ok("carmel", "exec", "perl", "-MBead::RoRun", "-e", 'print $Bead::RoRun::VERSION');
    is $app->stdout, "0.01", "the command loads the project's modules" or diag $app->stderr;

    # the command's arguments are the command's, not carmel's
    $app->run_ok("carmel", "exec", "perl", "--version");
    like $app->stdout, qr/This is perl/, "perl --version is perl's";
    unlike $app->stdout, qr/Carmel version/;
    $app->run_ok("carmel", "exec", "perl", "-e", 'print "@ARGV"', "--", "-h", "--version", "-v");
    is $app->stdout, "-h --version -v", "options after the command reach it";
    $app->run_ok("carmel", "exec", "perl", "argv.pl", "--help", "-v");
    is $app->stdout, "--help|-v\n", "a script's --help and -v are the script's";
    $app->run_ok("carmel", "exec", "--", "perl", "argv.pl", "-v");
    is $app->stdout, "-v\n", "a leading -- is dropped";
};

subtest 'carmel rollout' => sub {
    $app->run_ok("carmel", "rollout");
    my $lib = $app->dir->child("local/lib/perl5/Bead");
    ok -e $lib->child("RoRun.pm"), "carmel rollout copies the runtime requirement into local/";
    ok -e $lib->child("Ro$_.pm"), "and the $_ requirement, as Carmel's rollout does" for qw(Test Dev);

    # it takes no directory (PER-207)
    for my $opt (qw(--path -p -L)) {
        $app->run("carmel", "rollout", $opt, "elsewhere");
        isnt $app->exit_code, 0, "carmel rollout $opt DIR is refused";
    }
    ok !$app->dir->child('elsewhere')->exists, "and writes nothing there";

    # rollout is --frozen: a cpanfile the snapshot doesn't satisfy fails
    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    $app->write_cpanfile($cpanfile . "requires 'Bead::RoMissing';\n");
    $app->run("carmel", "rollout");
    isnt $app->exit_code, 0, "a requirement the snapshot doesn't have";
    $app->write_cpanfile($cpanfile);
};

subtest 'commands the alias refuses' => sub {
    for (["diff", qr/Use `bead diff`/], ["update", qr/Use `bead update \[MODULE\]`/], ["list", qr/Use `bead list`/]) {
        my ($cmd, $hint) = @$_;
        $app->run("carmel", $cmd);
        is $app->exit_code, 2, "carmel $cmd";
        like $app->stderr, qr/^bead carmel: `carmel $cmd` isn't supported/m;
        like $app->stderr, $hint, "naming the main-CLI form";
    }
};

done_testing;
