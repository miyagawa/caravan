# caravan: .zip releases, including one whose files sit at the archive's root. From
# cpanminus's xt/zip_root.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();

# Win32-SystemInfo needs Win32 modules that won't configure here: a dry run reads the
# unpacked zip's requirements, which shows the archive was read
$app->run_ok("lib", "install", "-L", "win", "-n", "dist:CJOHNSTON/Win32-SystemInfo-0.11.zip");
like $app->stdout, qr{^Win32-SystemInfo-0\.11 \(CJOHNSTON/Win32-SystemInfo-0\.11\.zip\)$}m, "the zip is a dist";
like $app->stdout, qr{^  Win32-API-}m, "its requirements were read from the unpacked zip";
unlike $app->stderr, qr/Bad archive/i;

for my $case (
    ["CPAN::Test::Dummy::Perl5::Make::Zip", "CPAN-Test-Dummy-Perl5-Make-Zip", "1.03", "A/AN/ANDK/CPAN-Test-Dummy-Perl5-Make-Zip-1.03.zip", "CPAN::Test::Dummy::Perl5::Make::Zip"],
    ["dist:JJONES/Finance-OFX-Parse-Simple-0.07.zip", "Finance-OFX-Parse-Simple", "0.07", "J/JJ/JJONES/Finance-OFX-Parse-Simple-0.07.zip", "Finance::OFX::Parse::Simple"],
) {
    my($target, $dist, $version, $pathname, $module) = @$case;
    (my $dir = $dist) =~ s/-/_/g;
    my $lib = $app->dir->child($dir);
    $app->run_ok("lib", "install", "-L", $dir, $target);
    is installed_version($lib, $dist), $version, "$target: $dist $version";
    is installed($lib)->{"$dist-$version"}{pathname}, $pathname;
    ok module_file($lib, $module), "$module in the lib";
}

done_testing;
