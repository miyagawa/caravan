# caravan carmel, the Carmel alias: `carmel install` (caravan install), `carmel exec [--] CMD`
# (caravan exec -- CMD) and `carmel rollout` (caravan install --frozen --local --with-test
# --with-develop, so the test and develop requirements are copied as Carmel's rollout
# copied them), and list, tree, show, look, diff and package, as the caravan commands of the
# same name. Each is checked by its effect: the snapshot, what exec loads and the
# arguments the command gets, what local/ holds, and what a refused command leaves.
# `carmel update` is refused: it would rewrite the snapshot by caravan's rules.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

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
my %d = map { $_ => dist("Caravan-Ro$_") } qw(Run Test Dev);

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Caravan::RoRun', url => 'file://$d{Run}';
on test => sub { requires 'Caravan::RoTest', url => 'file://$d{Test}' };
on develop => sub { requires 'Caravan::RoDev', url => 'file://$d{Dev}' };
CF
$app->write_file("argv.pl", 'print join("|", @ARGV), "\n";' . "\n");

subtest 'carmel install' => sub {
    $app->run_ok("carmel", "install");
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snapshot, qr/^  Caravan-Ro$_-0\.01$/m, "the snapshot pins Caravan-Ro$_" for qw(Run Test Dev);
    ok !$app->dir->child('local')->exists, "and copies nothing into local/";
};

subtest 'carmel exec' => sub {
    $app->run_ok("carmel", "exec", "perl", "-MCaravan::RoRun", "-e", 'print $Caravan::RoRun::VERSION');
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
    my $lib = $app->dir->child("local/lib/perl5/Caravan");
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
    $app->write_cpanfile($cpanfile . "requires 'Caravan::RoMissing';\n");
    $app->run("carmel", "rollout");
    isnt $app->exit_code, 0, "a requirement the snapshot doesn't have";
    $app->write_cpanfile($cpanfile);
};

subtest 'the read-only commands' => sub {
    $app->run_ok("carmel", "list");
    like $app->stdout, qr/^Caravan::RoRun \(/m, "carmel list";
    $app->run_ok("carmel", "tree");
    like $app->stdout, qr/^Caravan::RoRun \(/m, "carmel tree";
    $app->run_ok("carmel", "show", "Caravan::RoRun");
    like $app->stdout, qr/\ACaravan::RoRun \S+\n/, "carmel show runs caravan info";
    $app->run_ok("carmel", "info", "Caravan::RoRun");
    like $app->stdout, qr/^build: +\S+Caravan-RoRun/m, "carmel info too";
    $app->run("carmel", "diff");
    isnt $app->exit_code, 2, "carmel diff runs caravan diff" or diag $app->stderr;
    $app->run_ok("carmel", "package");
    ok $app->dir->child("vendor/cache/modules/02packages.details.txt.gz")->exists, "carmel package is caravan package";
    $app->dir->child("vendor")->remove_tree;
    $app->run("carmel", "list", "-v");
    is $app->exit_code, 2, "an option caravan doesn't take there is refused";
};

subtest 'commands the alias refuses' => sub {
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    $app->run("carmel", "update");
    is $app->exit_code, 2, "carmel update";
    like $app->stderr, qr/^caravan carmel: `carmel update` isn't supported; it would rewrite cpanfile\.snapshot by caravan's rules\. Run `caravan update \[MODULE\]`\./m;
    is $app->dir->child('cpanfile.snapshot')->slurp, $snapshot, "the snapshot is unchanged";
    $app->run("carmel", "reinstall");
    is $app->exit_code, 2, "carmel reinstall";
};

done_testing;
