# bead carton, the Carton alias: `carton install` (bead install --local), `install
# --deployment` (bead install --frozen --local), `exec CMD` (bead exec -- CMD), `list` and
# `tree` (bead list, bead tree). Each is checked by its effect: the snapshot, local/, what
# exec loads, the listing. Other commands, options and PERL_CARTON_* settings are refused,
# exit 2, naming the main-CLI form, and change nothing.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'bead';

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
my $dep = dist("Bead-CaDep");
my $top = dist("Bead-CaTop", prereq => "Bead::CaDep");

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Bead::CaTop', url => 'file://$top';
requires 'Bead::CaDep', url => 'file://$dep';
CF
my $local = $app->dir->child("local/lib/perl5/Bead");

subtest 'carton install --deployment without a snapshot' => sub {
    $app->run("carton", "install", "--deployment");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/cpanfile\.snapshot/, "naming the snapshot";
    ok !$app->dir->child("local")->exists, "and installs nothing";
};

subtest 'carton install' => sub {
    $app->run_ok("carton", "install");
    like $app->dir->child("cpanfile.snapshot")->slurp, qr/^  Bead-CaTop-0\.01$/m, "writes the snapshot";
    ok -e $local->child("CaTop.pm"), "and copies the modules into local/";
    ok -e $local->child("CaDep.pm");
};

subtest 'carton install --deployment' => sub {
    $app->clean_local;
    $app->run_ok("carton", "install", "--deployment");
    ok -e $local->child("CaTop.pm"), "the snapshot's modules, into local/";
};

subtest 'carton exec' => sub {
    $app->run_ok("carton", "exec", "perl", "-MBead::CaTop", "-e", 'print $Bead::CaTop::VERSION');
    is $app->stdout, "0.01", "the command loads the project's modules";
    $app->write_file("argv.pl", 'print join("|", @ARGV), "\n";' . "\n");
    $app->run_ok("carton", "exec", "--", "perl", "argv.pl", "-v");
    is $app->stdout, "-v\n", "with a leading --";
};

subtest 'carton list and tree' => sub {
    $app->run_ok("carton", "list");
    like $app->stdout, qr/^Bead::CaTop \(0\.01\)$/m, "bead list";
    $app->run_ok("carton", "tree");
    like $app->stdout, qr/^Bead::CaTop \(0\.01\)$/m, "bead tree";
    like $app->stdout, qr/^Bead::CaDep \(0\.01\)$/m;
};

subtest 'what the alias refuses' => sub {
    for (["bundle", qr/Use `bead package`/], ["update", qr/Use `bead update \[MODULE\]`/], ["check", qr/Use `bead install --frozen`/]) {
        my ($cmd, $hint) = @$_;
        $app->run("carton", $cmd);
        is $app->exit_code, 2, "carton $cmd";
        like $app->stderr, qr/^bead carton: `carton $cmd` isn't supported/m;
        like $app->stderr, $hint, "naming the main-CLI form";
    }
    ok !$app->dir->child("vendor")->exists, "bundle writes nothing";

    $app->run("carton", "install", "--path", "elsewhere");
    is $app->exit_code, 2, "install --path";
    like $app->stderr, qr/^bead carton: --path isn't supported/m;
    {
        local $ENV{PERL_CARTON_PATH} = "elsewhere";
        $app->run("carton", "install");
    }
    is $app->exit_code, 2, "PERL_CARTON_PATH";
    like $app->stderr, qr/^bead carton: PERL_CARTON_PATH isn't supported/m;
    ok !$app->dir->child("elsewhere")->exists, "and nothing goes there";
};

done_testing;
