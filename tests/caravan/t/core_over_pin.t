# caravan: with requires 'perl', the snapshot pins a dual-life module whose core copy on that perl
# is older than a requirement. On a perl whose own core copy is newer, caravan install uses core
# in place of the pin, and leaves the snapshot as it is for the older perls.
use strict;
use Digest::SHA ();
use File::Temp ();
use IO::Compress::Gzip qw(gzip $GzipError);
use Module::CoreList ();
use Path::Tiny ();
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

# Text::Balanced is 1.95 in perl 5.8.1's core, and 2.0.0 or newer in every perl since 5.10
my $core = $Module::CoreList::version{$]}{'Text::Balanced'};
plan skip_all => "this perl's core Text::Balanced isn't newer than 1.97" unless $core && version->parse($core) > version->parse("1.97");

my $tp = $Module::CoreList::version{$]}{'Text::ParseWords'};

# fake releases of dual-life modules, and dists that depend on them, on a local index
my $src = Path::Tiny->tempdir;
my $pan = Path::Tiny->tempdir;
my $authors = $pan->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
$pan->child('modules')->mkpath;
sub dist {
    my ($name, $v, %req) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $file = "lib/$module.pm") =~ s{::}{/}g;
    my $dir = $src->child("$name-$v");
    $dir->child($file)->parent->mkpath;
    $dir->child($file)->spew("package $module;\nour \$VERSION = '$v';\n1;\n");
    $dir->child('Makefile.PL')->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$v');\n");
    my $req = join ",", map qq{"$_": "$req{$_}"}, sort keys %req;
    $dir->child('META.json')->spew(qq({"name": "$name", "version": "$v", "abstract": "x", "author": ["x"], "license": ["perl_5"], "dynamic_config": 0, "meta-spec": {"version": 2}, "release_status": "stable", "prereqs": {"runtime": {"requires": {$req}}}}\n));
    system("tar", "czf", $authors->child("$name-$v.tar.gz"), "-C", $src, "$name-$v") == 0 or die;
    [$module, $v, "$name-$v.tar.gz"];
}
my %rel = (
    tb197  => dist("Text-Balanced", "1.97"),
    tb9901 => dist("Text-Balanced", "99.01"),
    tb201  => dist("Text-Balanced", "2.01"),
    tpw    => dist("Text-ParseWords", "3.22"),
    app    => dist("Caravan-CoApp", "0.01", "Text::Balanced" => "1.96"),
    cap    => dist("Zed-CoCap", "0.01", "Text::Balanced" => "< 2"),
    other  => dist("Caravan-CoOther", "0.01"),
);
my $index = sub {
    my $t = "File: 02packages.details.txt\nLine-Count: " . scalar(@_) . "\n\n";
    $t .= sprintf("%-40s %s  L/LO/LOCAL/%s\n", @{ $rel{$_} }) for @_;
    gzip \$t => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
};
$index->(qw(tb197 tpw app cap other));
my $toml = "[[index]]\nname = \"pan\"\nurl = \"file://$pan\"\ndefault = true\n";
my $digest = sub { my $app = shift; join " ", map Digest::SHA::sha256_hex($app->dir->child($_)->slurp_raw), "cpanfile.snapshot", "cpanfile.snapshot.sha256" };
my $loads = sub {
    my ($app, $module) = @_;
    $app->run_ok("exec", "perl", "-M$module", "-e", "print \$${module}::VERSION");
    $app->stdout;
};
# a project with the files of another: the same snapshot on a cold cache
my $copy = sub {
    my ($from) = @_;
    my $app = cli(clean => 1);
    $from->dir->child($_)->copy($app->dir->child($_)) for grep -e $from->dir->child($_), qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 caravan.toml);
    $app;
};
my $new = sub {
    my ($cpanfile) = @_;
    my $app = cli(clean => 1);
    $app->write_file('caravan.toml', $toml);
    $app->write_cpanfile($cpanfile);
    $app;
};

subtest "a pin older than this perl's core: core is used, the snapshot is kept" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-1\.97$/m, "5.8.1's core is too old: the snapshot pins CPAN's";
    like $app->stdout . $app->stderr, qr/^Using core Text::Balanced \Q$core\E \(perl [\d.]+\) in place of the pinned Text-Balanced-1\.97$/m, "said once" or diag $app->stdout, $app->stderr;
    my $before = $digest->($app);

    $app->run_ok("install");
    is $digest->($app), $before, "caravan install again: the snapshot and its .sha256 are unchanged";
    $app->run_ok("install", "--frozen");
    is $digest->($app), $before, "--frozen passes, and changes nothing";
    $app->run_ok("exec", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, $core, "exec loads core's";
    is $app->stderr, "", "and says nothing is missing from the install" or diag $app->stderr;
    $app->run_ok("run", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, $core, "so does run";
    $app->run_ok("list");
    like $app->stdout, qr/^Text::Balanced \(\Q$core\E, core; cpanfile\.snapshot pins Text-Balanced-1\.97\)$/m, "list says which is used";
    $app->run_ok("install", "--local");
    ok !-e $app->dir->child('local/lib/perl5/Text/Balanced.pm'), "--local doesn't copy the pin";
    $app->run_ok("update");
    is $digest->($app), $before, "caravan update with nothing newer keeps the pin";
};

subtest "no requires 'perl': a pin made on an older perl stays in the snapshot" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    # as if written on 5.8.1, where core doesn't satisfy it
    $app->write_cpanfile("requires 'Text::Balanced', '1.96';\n");
    my $before = $digest->($app);
    $app->run_ok("install");
    is $digest->($app), $before, "caravan install: the snapshot and its .sha256 are unchanged" or diag $app->dir->child('cpanfile.snapshot')->slurp;
    is $loads->($app, "Text::Balanced"), $core, "exec loads core's";
    $app->run_ok("update");
    is $digest->($app), $before, "caravan update: unchanged";
    my ($entry) = $app->dir->child('cpanfile.snapshot')->slurp =~ /^(  Text-Balanced-1\.97\n(?:    .*\n)+)/m;
    my ($hash) = $app->dir->child('cpanfile.snapshot.sha256')->slurp =~ /^(.*Text-Balanced-1\.97.*)$/m;
    ok $entry && $hash, "pinned, with its hash";
    $app->run_ok("add", "Caravan::CoOther");
    my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snap, qr/^  Caravan-CoOther-0\.01$/m, "caravan add Caravan::CoOther adds it";
    ok index($snap, $entry) >= 0, "and leaves the pin as it was";
    like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/^\Q$hash\E$/m, "with its hash";
};

subtest "two pins left to core, added in separate commands" => sub {
    plan skip_all => "this perl's core Text::ParseWords isn't newer than 3.22" unless version->parse($tp) > version->parse("3.22");
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    $app->run_ok("add", "Text::ParseWords>=3.22");
    like $app->stdout . $app->stderr, qr/^Using core Text::ParseWords \Q$tp\E \(perl [\d.]+\) in place of the pinned Text-ParseWords-3\.22$/m, "the new one is left to core" or diag $app->stdout, $app->stderr;
    my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snap, qr/^  Text-Balanced-1\.97$/m, "the snapshot keeps the first";
    like $snap, qr/^  Text-ParseWords-3\.22$/m, "and pins the second";
    is $loads->($app, "Text::Balanced"), $core, "exec loads core's for both, warm";
    is $loads->($app, "Text::ParseWords"), $tp;
    $app->run_ok("list");
    like $app->stdout, qr/^Text::Balanced \(\Q$core\E, core; cpanfile\.snapshot pins Text-Balanced-1\.97\)$/m, "list marks both";
    like $app->stdout, qr/^Text::ParseWords \(\Q$tp\E, core; cpanfile\.snapshot pins Text-ParseWords-3\.22\)$/m;
    my $before = $digest->($app);

    # the same project on a cold cache: nothing to build
    my $cold = $copy->($app);
    $cold->run_ok("install");
    is $digest->($cold), $before, "cold: the snapshot is unchanged";
    like $cold->stdout . $cold->stderr, qr/^Up to date \(0 dists\)$/m, "nothing built for them" or diag $cold->stdout, $cold->stderr;
    is $loads->($cold, "Text::Balanced"), $core, "exec loads core's for both, cold";
    is $loads->($cold, "Text::ParseWords"), $tp;
};

subtest "--frozen on a clean machine: a dependency's pin left to core isn't fetched" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Caravan::CoApp';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-1\.97$/m, "Caravan-CoApp's Text::Balanced is pinned";
    my $before = $digest->($app);
    my $gone = $authors->child("Text-Balanced-1.97.tar.gz");
    $gone->move("$gone.away");
    my $cold = $copy->($app);
    $cold->run("install", "--frozen");
    $gone->sibling("Text-Balanced-1.97.tar.gz.away")->move($gone);
    is $cold->exit_code, 0, "installs without its archive" or diag $cold->stderr;
    is $digest->($cold), $before, "the snapshot is unchanged";
    is $loads->($cold, "Text::Balanced"), $core, "exec loads core's";
    is $loads->($cold, "Caravan::CoApp"), "0.01", "and the dependency";
};

subtest "a requirement core's version doesn't meet keeps the pin" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\nrequires 'Zed::CoCap';\n");
    $app->run_ok("install");
    unlike $app->stdout . $app->stderr, qr/Using core/, "Zed::CoCap wants Text::Balanced < 2: no note" or diag $app->stdout;
    {
        local $ENV{CARAVAN_TRACE} = 1;
        $app->run_ok("install");
        like $app->stderr, qr/core ruled out for \["Text-Balanced-1\.97"\]/, "the walk took core first, then the requirement after it ruled core out" or diag $app->stderr;
    }
    is $loads->($app, "Text::Balanced"), "1.97", "exec loads the pin";
    $app->run_ok("list");
    like $app->stdout, qr/^Text-Balanced \(1\.97\)$|^Text::Balanced \(1\.97\)$/m, "list names the pin" or diag $app->stdout;
    unlike $app->stdout, qr/core;/, "not core";
    $app->run_ok("install", "--local");
    ok -e $app->dir->child('local/lib/perl5/Text/Balanced.pm'), "--local copies it";
};

subtest "caravan update moves a pin core is used in place of, as on any perl" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    my $other = $copy->($app);
    $index->(qw(tb9901 tpw app cap other));
    $app->run_ok("update");
    my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snap, qr/^  Text-Balanced-99\.01$/m, "CPAN has 99.01: a plain update takes it, as on the floor perl";
    is $loads->($app, "Text::Balanced"), "99.01", "newer than core: exec loads it";
    SKIP: {
        my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
        my ($perl) = grep { my $v = `$_ -e 'print \$]'`; $v >= 5.024 && $v != $] } sort glob "$root/versions/5.*/bin/perl";
        skip "needs a second perl 5.24 or newer in plenv", 1 unless $perl;
        local $ENV{CARAVAN_PERL} = $perl;
        $other->run_ok("update");
        is $other->dir->child('cpanfile.snapshot')->slurp, $snap, "the same update on $perl writes the same snapshot";
    }
    SKIP: {
        skip "this perl's core Text::Balanced isn't newer than 2.01", 4 unless version->parse($core) > version->parse("2.01");
        my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
        $index->(qw(tb197 tpw app cap other));
        $app->run_ok("install");
        $index->(qw(tb201 tpw app cap other));
        $app->run_ok("update");
        like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-2\.01$/m, "a plain update takes 2.01, older than core";
        is $loads->($app, "Text::Balanced"), $core, "and core is still used in place of it";
        my $before = $digest->($app);
        $app->run_ok("update", "Text::Balanced");
        like $app->stderr, qr/^Text::Balanced is up to date: Text-Balanced-2\.01 is the newest release/m, "naming it then: up to date" or diag $app->stderr;
        is $digest->($app), $before, "and unchanged";
    }
    $index->(qw(tb197 tpw app cap other));
};

subtest "no requires 'perl': caravan update moves the pin, though core satisfies the new minimum" => sub {
    plan skip_all => "this perl's core Text::Balanced isn't newer than 2.01" unless version->parse($core) > version->parse("2.01");
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    # as if written on 5.8.1, where core doesn't satisfy it
    $app->write_cpanfile("requires 'Text::Balanced', '1.96';\n");
    my $plain = $copy->($app);
    $index->(qw(tb201 tpw app cap other));
    $app->run_ok("update", "Text::Balanced");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-2\.01$/m, "caravan update Text::Balanced pins 2.01" or diag $app->dir->child('cpanfile.snapshot')->slurp;
    is $loads->($app, "Text::Balanced"), $core, "core is used in place of it";
    $plain->run_ok("update");
    like $plain->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-2\.01$/m, "so does a plain update" or diag $plain->dir->child('cpanfile.snapshot')->slurp;
    $index->(qw(tb197 tpw app cap other));
};

subtest "caravan update that leaves the pin as it is doesn't fetch it" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    my $before = $digest->($app);
    my $gone = $authors->child("Text-Balanced-1.97.tar.gz");
    $gone->move("$gone.away");
    my $cold = $copy->($app);
    $cold->run("update", "Text::Balanced");
    my ($named_exit, $named_err) = ($cold->exit_code, $cold->stderr);
    my $named_digest = $digest->($cold);
    $cold->run("update");
    $gone->sibling("Text-Balanced-1.97.tar.gz.away")->move($gone);
    is $named_exit, 0, "caravan update Text::Balanced on a clean machine, without the pin's archive" or diag $named_err;
    like $named_err, qr/^Text::Balanced is up to date: Text-Balanced-1\.97 is the newest release/m, "says it's up to date";
    is $named_digest, $before, "and changes nothing";
    is $cold->exit_code, 0, "a plain update too" or diag $cold->stderr;
    is $digest->($cold), $before, "unchanged";
    is $loads->($cold, "Text::Balanced"), $core, "exec loads core's";
};

subtest "a requirement the floor's core satisfies pins nothing" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.90';\n");
    $app->run_ok("install");
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Text-Balanced/, "5.8.1's core 1.95 satisfies it";
};

subtest "a requirement no release satisfies on the floor perl" => sub {
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.98';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "fails, though this perl's core has it";
    like $app->stderr, qr/^  core Text::Balanced \S+, in perl 5\.[\d.]+ and later, satisfies it: raise the cpanfile's requires 'perl' to '5\.\d+'$/m, "says which perl's core would" or diag $app->stderr;
};

subtest "caravan lib install of a module this perl's core has newer than CPAN" => sub {
    my %c = %{ $Module::CoreList::version{$]} };
    plan skip_all => "this perl's core lib and Cwd aren't newer than 0.63 and 3.75"
        unless version->parse($c{lib}) > version->parse("0.63") && version->parse($c{Cwd}) > version->parse("3.75");
    my $cpan = Path::Tiny->tempdir;
    $cpan->child('modules')->mkpath;
    my $t = "File: 02packages.details.txt\nLine-Count: 2\n\n"
        . sprintf("%-40s %s  S/SM/SMUELLER/lib-0.63.tar.gz\n", "lib", "0.63")
        . sprintf("%-40s %s  X/XS/XSAWYERX/PathTools-3.75.tar.gz\n", "Cwd", "3.75");
    gzip \$t => $cpan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    my $app = cli();
    my $lib = Path::Tiny->tempdir;
    $app->run_ok("lib", "install", "-L", "$lib", "--default-index", "file://$cpan", "lib", "Cwd");
    like $app->stderr, qr/^lib is up to date\. \(\Q$c{lib}\E\)$/m, "lib: core's is newer" or diag $app->stderr;
    like $app->stderr, qr/^Cwd is up to date\. \(\Q$c{Cwd}\E\)$/m, "Cwd: core's is newer";
};

subtest "a pin newer than core is installed" => sub {
    $index->(qw(tb9901));
    my $app = $new->("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '99';\n");
    $app->run_ok("install");
    unlike $app->stdout . $app->stderr, qr/Using core/, "no note";
    $app->run_ok("exec", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, "99.01", "exec loads the pin";
};

done_testing;
