# caravan carton, the Carton alias: `carton install` (caravan install --local), `install
# --deployment` (caravan install --frozen --local), `exec CMD` (caravan exec -- CMD), `list`,
# `tree`, `show` (from the snapshot on a fresh checkout too) and `bundle` (caravan package),
# with PERL_CARTON_CPANFILE as --cpanfile. Each is checked by its effect: the snapshot,
# local/, what exec loads, the listing, vendor/cache. `carton update` (it would rewrite the
# snapshot by caravan's rules), `check` (caravan has no check that installs nothing), `install
# --cached` (Carton's falls back to CPAN), other options and PERL_CARTON_PATH are refused,
# exit 2, naming the main-CLI form, and change nothing.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, %opt) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-0.01";
    system("mkdir", "-p", "$dir/lib/" . ($path =~ s{/[^/]+$}{}r)) == 0 or die;
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module;\nour \$VERSION = '0.01';\n1;\n"; close $pm;
    my $prereq = $opt{prereq} ? "PREREQ_PM => { '$opt{prereq}' => 0 }," : "";
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '0.01', $prereq);\n";
    close $mf;
    system("tar", "czf", "$src/$name-0.01.tar.gz", "-C", $src, "$name-0.01") == 0 or die;
    "$src/$name-0.01.tar.gz";
}
my $dep = dist("Caravan-CaDep");
my $top = dist("Caravan-CaTop", prereq => "Caravan::CaDep");

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Caravan::CaTop', url => 'file://$top';
requires 'Caravan::CaDep', url => 'file://$dep';
CF
my $local = $app->dir->child("local/lib/perl5/Caravan");

subtest 'carton install --deployment without a snapshot' => sub {
    $app->run("carton", "install", "--deployment");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/cpanfile\.snapshot/, "naming the snapshot";
    ok !$app->dir->child("local")->exists, "and installs nothing";
};

subtest 'carton install' => sub {
    $app->run_ok("carton", "install");
    like $app->dir->child("cpanfile.snapshot")->slurp, qr/^  Caravan-CaTop-0\.01$/m, "writes the snapshot";
    ok -e $local->child("CaTop.pm"), "and copies the modules into local/";
    ok -e $local->child("CaDep.pm");
};

subtest 'carton install --deployment' => sub {
    $app->clean_local;
    $app->run_ok("carton", "install", "--deployment");
    ok -e $local->child("CaTop.pm"), "the snapshot's modules, into local/";
};

subtest 'carton exec' => sub {
    $app->run_ok("carton", "exec", "perl", "-MCaravan::CaTop", "-e", 'print $Caravan::CaTop::VERSION');
    is $app->stdout, "0.01", "the command loads the project's modules";
    $app->write_file("argv.pl", 'print join("|", @ARGV), "\n";' . "\n");
    $app->run_ok("carton", "exec", "--", "perl", "argv.pl", "-v");
    is $app->stdout, "-v\n", "with a leading --";
};

subtest 'carton list and tree' => sub {
    $app->run_ok("carton", "list");
    like $app->stdout, qr/^Caravan::CaTop \(0\.01\)$/m, "caravan list";
    $app->run_ok("carton", "tree");
    like $app->stdout, qr/^Caravan::CaTop \(0\.01\)$/m, "caravan tree";
    like $app->stdout, qr/^Caravan::CaDep \(0\.01\)$/m;
};

subtest 'carton show and bundle' => sub {
    $app->run_ok("carton", "show", "Caravan::CaTop");
    like $app->stdout, qr/^build: +\S+Caravan-CaTop/m, "caravan info";

    # a fresh checkout: the snapshot, nothing built
    my $fresh = cli(clean => 1);
    $fresh->write_cpanfile($app->dir->child('cpanfile')->slurp);
    $fresh->write_file('cpanfile.snapshot', $app->dir->child('cpanfile.snapshot')->slurp);
    $fresh->run_ok("carton", "show", "Caravan::CaDep");
    like $fresh->stdout, qr/\ACaravan::CaDep 0\.01\n.*^build: +not built: run caravan install/ms, "carton show answers from the snapshot";
    ok !$fresh->dir->child('.caravan')->exists, "and installs nothing";

    $app->run_ok("carton", "bundle");
    ok $app->dir->child("vendor/cache/modules/02packages.details.txt.gz")->exists, "carton bundle is caravan package";
    $app->dir->child("vendor")->remove_tree;
};

subtest 'PERL_CARTON_CPANFILE' => sub {
    $app->write_file("cpanfile.dep", "requires 'Caravan::CaDep', url => 'file://$dep';\n");
    local $ENV{PERL_CARTON_CPANFILE} = "cpanfile.dep";
    $app->run("carton", "install");
    is $app->exit_code, 1, "local/ is the other cpanfile's: refused" or diag $app->stderr;
    $app->clean_local;
    $app->run_ok("carton", "install");
    ok $app->dir->child("cpanfile.dep.snapshot")->exists, "carton install installs that cpanfile";
    $app->run_ok("carton", "list");
    unlike $app->stdout, qr/Caravan::CaTop/, "and carton list lists it";
    $app->clean_local;
};

subtest 'what the alias refuses' => sub {
    my $snapshot = $app->dir->child("cpanfile.snapshot")->slurp;
    $app->run("carton", "update");
    is $app->exit_code, 2, "carton update";
    like $app->stderr, qr/^caravan carton: `carton update` isn't supported; it would rewrite cpanfile\.snapshot by caravan's rules\. Run `caravan update \[MODULE\]`\./m;
    is $app->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is unchanged";
    $app->run("carton", "check");
    is $app->exit_code, 2, "carton check";
    like $app->stderr, qr/^caravan carton: `carton check` isn't supported; it only checks.*`caravan install --frozen` installs/m;
    $app->run("carton", "install", "--cached");
    is $app->exit_code, 2, "carton install --cached";
    like $app->stderr, qr/^caravan carton: --cached isn't supported; .*`caravan install --cached --local`/m;

    $app->run("carton", "install", "--path", "elsewhere");
    is $app->exit_code, 2, "install --path";
    like $app->stderr, qr/^caravan carton: --path isn't supported/m;
    {
        local $ENV{PERL_CARTON_PATH} = "elsewhere";
        $app->run("carton", "install");
    }
    is $app->exit_code, 2, "PERL_CARTON_PATH";
    like $app->stderr, qr/^caravan carton: PERL_CARTON_PATH isn't supported/m;
    ok !$app->dir->child("elsewhere")->exists, "and nothing goes there";
};

done_testing;
