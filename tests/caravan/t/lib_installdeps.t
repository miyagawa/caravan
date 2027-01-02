# caravan lib installdeps: a checkout's requirements go into the lib, and the checkout doesn't.
# They come from its cpanfile if it has one (--cpanfile FILE names another), else from the
# MYMETA its Makefile.PL or Build.PL writes, after the configure requirements in its META are
# installed. The build, test and runtime requirements by default, develop ones with
# --with-develop. No snapshot and no .caravan/ in the checkout.
use strict;
use Test::More;
use Path::Tiny ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use IO::Compress::Gzip qw(gzip $GzipError);

my $src = Path::Tiny->tempdir;
sub dist {
    my ($name, $version, $configure) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = $src->child("$name-$version");
    $dir->child("lib/$path.pm")->parent->mkpath;
    $dir->child("lib/$path.pm")->spew("package $module;\nour \$VERSION = '$version';\n1;\n");
    $dir->child("Makefile.PL")->spew(($configure ? "use $configure;\n" : "") . "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n");
    $dir->child("META.json")->spew(qq({"name":"$name","version":"$version","meta-spec":{"version":2},"prereqs":{"configure":{"requires":{"$configure":"0","ExtUtils::MakeMaker":"0"}}}})) if $configure;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my @dists = ((map { dist("Caravan-$_", "0.01") } qw(IdRun IdTest IdDev IdConf IdOther IdConfOnly)), dist("Caravan-IdNeedsConf", "0.01", "Caravan::IdConfOnly"));

my $pan = Path::Tiny->tempdir;
{
    my $authors = $pan->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    $pan->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: " . @dists . "\n\n";
    for my $d (@dists) {
        Path::Tiny::path($d)->copy($authors);
        my $file = Path::Tiny::path($d)->basename;
        (my $module = $file) =~ s/-[\d.]+\.tar\.gz$//;
        $module =~ s/-/::/g;
        $text .= sprintf("%-40s %s  %s\n", $module, "0.01", "L/LO/LOCAL/$file");
    }
    gzip \$text => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
my @pan = ("--default-index", "file://$pan");

my $makefile_pl = <<'PL';
use ExtUtils::MakeMaker;
WriteMakefile(
    NAME => 'My::App', VERSION => '1',
    PREREQ_PM => { 'Caravan::IdRun' => 0 },
    TEST_REQUIRES => { 'Caravan::IdTest' => 0 },
    META_MERGE => { 'meta-spec' => { version => 2 }, prereqs => { develop => { requires => { 'Caravan::IdDev' => 0 } } } },
);
PL

subtest 'a Makefile.PL' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", $makefile_pl);
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Running Makefile\.PL in \. to read its requirements$/m, "says it runs Makefile.PL";
    my $local = $app->dir->child("local");
    is installed_version($local, "Caravan-IdRun"), "0.01", "the runtime requirement";
    is installed_version($local, "Caravan-IdTest"), "0.01", "the test requirement";
    ok !installed_version($local, "Caravan-IdDev"), "not the develop one";
    ok !installed_version($local, "My-App"), "not the checkout";
    ok $app->dir->child("MYMETA.json")->exists, "Makefile.PL ran in the checkout";
    ok !$app->dir->child("cpanfile.snapshot")->exists && !$app->dir->child(".caravan")->exists, "no snapshot, no .caravan/";

    $app->run("lib", "installdeps", "-L", "local", "--with-develop", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($local, "Caravan-IdDev"), "0.01", "--with-develop";

    $app->run("lib", "installdeps", "-L", "local", "--with-develop", "-q", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stderr, "", "-q: nothing";
    $app->run("lib", "installdeps", "-L", "local", "--with-develop", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^The dependencies of \. are up to date in \S+local$/m, "again: up to date";
    unlike $app->stderr, qr/^Installed/m, "nothing installed";

    # another directory, named as a path
    my $other = cli(clean => 1);
    $other->dir->child("app")->mkpath;
    $other->write_file("app/Makefile.PL", $makefile_pl);
    $other->run("lib", "installdeps", "-L", "lib", @pan, "./app");
    is $other->exit_code, 0 or diag $other->stderr;
    is installed_version($other->dir->child("lib"), "Caravan-IdRun"), "0.01", "./DIR";
    ok $other->dir->child("app/MYMETA.json")->exists, "its Makefile.PL ran in it";
};

subtest 'a Build.PL, with a configure requirement in META.json' => sub {
    my $app = cli(clean => 1);
    # a Build.PL that needs its configure requirement, and writes MYMETA.json and Build
    $app->write_file("Build.PL", <<'PL');
use Caravan::IdConf;
open my $f, '>', 'MYMETA.json' or die;
print $f '{"name":"My-App","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Caravan::IdRun":"0"}}}}';
close $f;
open $f, '>', 'Build' or die; print $f "exit 0;\n"; close $f;
PL
    $app->write_file("META.json", '{"name":"My-App","version":"1","meta-spec":{"version":2},"dynamic_config":1,"prereqs":{"configure":{"requires":{"Caravan::IdConf":"0"}}}}');
    $app->write_file("Makefile.PL", "die 'Build.PL runs when there are both';\n");
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    like $app->stderr, qr/^Running Build\.PL in \. to read its requirements$/m, "says it runs Build.PL";
    is installed_version($local, "Caravan-IdConf"), "0.01", "the configure requirement, which Build.PL loaded";
    is installed_version($local, "Caravan-IdRun"), "0.01", "MYMETA's requirement";
};

subtest 'a cpanfile' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::IdRun';\non test => sub { requires 'Caravan::IdTest' };\non develop => sub { requires 'Caravan::IdDev' };\n");
    $app->write_file("Makefile.PL", "die 'the cpanfile wins';\n");
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    like $app->stderr, qr/^Reading the requirements from cpanfile \(Makefile\.PL isn't run\)$/m, "says it reads the cpanfile";
    is installed_version($local, "Caravan-IdRun"), "0.01", "the cpanfile's, not Makefile.PL's";
    is installed_version($local, "Caravan-IdTest"), "0.01", "its test requirement";
    ok !installed_version($local, "Caravan-IdDev"), "not its develop one";
    ok !$app->dir->child("MYMETA.json")->exists, "Makefile.PL didn't run";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "no snapshot";

    $app->write_file("other.cpanfile", "requires 'Caravan::IdOther';\n");
    $app->run("lib", "installdeps", "-L", "other", "--cpanfile", "other.cpanfile", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Reading the requirements from other\.cpanfile \(Makefile\.PL isn't run\)$/m;
    is installed_version($app->dir->child("other"), "Caravan-IdOther"), "0.01", "--cpanfile FILE";
    ok !installed_version($app->dir->child("other"), "Caravan-IdRun"), "instead of the checkout's";
};

subtest "a dependency's configure requirement" => sub {
    # cold: Caravan-IdNeedsConf is built here, with Caravan::IdConfOnly to configure it
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::IdNeedsConf';\n");
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-IdNeedsConf"), "0.01", "the requirement";
    ok !installed_version($app->dir->child("local"), "Caravan-IdConfOnly"), "not what it needed to configure";
};

subtest "the cpanfile's mirror" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'file://$pan';\nrequires 'Caravan::IdRun';\n");
    $app->run("lib", "installdeps", "-L", "local");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-IdRun"), "0.01", "is asked";
};

subtest '--pure-perl' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", $makefile_pl);
    $app->run("lib", "installdeps", "-L", "local", "--pure-perl", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-IdRun"), "0.01";
    ok $app->dir->child("MYMETA.json")->exists, "Makefile.PL ran in the checkout, not a copy";
};

subtest 'configure fails' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", "die 'no';\n");
    # what an earlier run's Makefile.PL wrote isn't what this one needs
    $app->write_file("MYMETA.json", '{"name":"My-App","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Caravan::IdRun":"0"}}}}');
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 1, "the install fails";
    like $app->stderr, qr/Configuring \S+ failed, so its requirements aren't known/, "saying why";
    ok !$app->dir->child("local")->exists, "nothing installed";

    my $bad = cli(clean => 1);
    $bad->write_cpanfile("requires foobar;\n");
    $bad->run("lib", "installdeps", "-L", "local", @pan);
    is $bad->exit_code, 1, "a cpanfile that doesn't load";
    unlike $bad->stderr, qr/up to date/;
};

subtest 'x_static_install: the script runs' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", $makefile_pl);
    $app->write_file("META.json", '{"name":"My-App","version":"1","meta-spec":{"version":2},"x_static_install":1,"prereqs":{"configure":{"requires":{"ExtUtils::MakeMaker":"0"}}}}');
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Running Makefile\.PL in \./m;
    is installed_version($app->dir->child("local"), "Caravan-IdRun"), "0.01", "what the MYMETA it writes requires";
};

subtest 'no MYMETA after configure' => sub {
    my $app = cli(clean => 1);
    $app->write_file("Makefile.PL", "open my \$f, '>', 'Makefile' or die; print \$f qq{all:\\n}; close \$f;\n");
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 1, "fails" or diag $app->stderr;
    like $app->stderr, qr/wrote no MYMETA\.json, so its requirements aren't known/;
    unlike $app->stderr, qr/up to date/;
};

subtest "a relative mirror in the checkout's cpanfile" => sub {
    my $app = cli(clean => 1);
    $app->dir->child("app")->mkpath;
    symlink "$pan", $app->dir->child("app/darkpan") or die;
    $app->write_file("app/cpanfile", "requires 'Caravan::IdRun', dist => 'LOCAL/Caravan-IdRun-0.01.tar.gz', mirror => 'file:darkpan';\n");
    $app->run("lib", "installdeps", "-L", "local", "./app");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-IdRun"), "0.01", "is from the cpanfile's directory";
};

subtest 'caravan exec afterwards' => sub {
    # not a project install: exec says so, and that local/ works without it
    my $hint = qr/^Found \.\/local\/lib\/perl5\. To use it without caravan exec, add it to PERL5LIB\.$/m;
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::IdRun';\n");
    $app->run("lib", "installdeps", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    $app->run("exec", "perl", "-e1");
    is $app->exit_code, 1;
    like $app->stderr, qr/isn't installed yet .*run `caravan install` first\n$hint/, "with a cpanfile";

    my $mm = cli(clean => 1);
    $mm->write_file("Makefile.PL", $makefile_pl);
    $mm->run("exec", "perl", "-e1");
    unlike $mm->stderr, qr/Found/, "no local/: no hint";
    $mm->run("lib", "installdeps", "-L", "local", @pan);
    $mm->run("exec", "perl", "-e1");
    is $mm->exit_code, 2;
    like $mm->stderr, $hint, "without a cpanfile";
};

subtest 'refused' => sub {
    my $app = cli(clean => 1);
    $app->run("lib", "installdeps", "-L", "local");
    is $app->exit_code, 2, "nothing to read";
    like $app->stderr, qr/^error: \. has no cpanfile, Makefile\.PL or Build\.PL$/m;
    $app->write_file("dist.ini", "name = My-App\n");
    $app->run("lib", "installdeps", "-L", "local");
    like $app->stderr, qr/It's a Dist::Zilla checkout \(dist\.ini\): run `dzil build`/, "a Dist::Zilla checkout";
    $app->dir->child("app")->mkpath;
    $app->write_file("app/Makefile.PL", $makefile_pl);
    $app->run("lib", "installdeps", "-L", "local", "app");
    is $app->exit_code, 2, "a bare word";
    like $app->stderr, qr/^error: app isn't a path: caravan lib installdeps takes a directory, so write it as a path, such as \.\/app or a full path$/m;
    $app->run("lib", "installdeps", "-L", "local", "./app", "--cpanfile", "nope");
    like $app->stderr, qr/^error: --cpanfile nope: there's no such file$/m, "--cpanfile that isn't there";
    ok !$app->dir->child("local")->exists, "nothing installed";
};

done_testing;
